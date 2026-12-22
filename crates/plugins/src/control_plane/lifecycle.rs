use std::sync::Arc;

use super::*;
use crate::{
    CapabilityBroker, CapabilityGrant, PluginActivation, PluginError, PluginPackage,
    WorkerHostError, contribution::descriptors_for_package,
};

pub(super) enum Withdrawal<'a> {
    Retire,
    Disable,
    Quarantine(&'a str),
}

impl PluginControlPlane {
    pub(super) async fn enable_deferred_worker(&self, plugin_id: &str) -> Result<(), PluginError> {
        let plugin = self
            .registry
            .plugin(plugin_id)
            .await?
            .ok_or_else(|| PluginError::not_found(plugin_id))?;
        let _ = self.auto_satisfy_plugin_dependencies(&plugin.package).await;
        {
            let _plugin_guard = self.activations.lock_plugin(plugin_id).await;
            let plugin = self
                .registry
                .plugin(plugin_id)
                .await?
                .ok_or_else(|| PluginError::not_found(plugin_id))?;
            self.require_plugin_dependencies(&plugin.package).await?;
            let generation = self.registry.create_candidate(plugin_id).await?;
            let grants = candidate_capability_grants(&plugin.package, &[], &[])?;
            if let Err(error) = self
                .publish_generation_locked(generation, &plugin.package, &grants)
                .await
            {
                let _ = self
                    .registry
                    .fail_candidate(generation, error.message())
                    .await;
                return Err(error);
            }
        }
        self.refresh_live_projections().await
    }

    pub async fn sync_official_product_mcp_gate(&self) -> Result<(), PluginError> {
        self.refresh_live_projections().await
    }

    pub(super) async fn plugin_is_live(&self, plugin_id: &str) -> Result<bool, PluginError> {
        Ok(self.registry.active_generation(plugin_id).await?.is_some())
    }

    pub(super) async fn refresh_live_projections(&self) -> Result<(), PluginError> {
        let plugins = self.registry.list_plugins().await?;
        let mut live = Vec::new();
        for plugin in plugins {
            if plugin.activation == PluginActivation::Enabled
                && self.plugin_is_live(plugin.id()).await?
            {
                live.push(plugin);
            }
        }
        self.official_mcp.sync_from_plugins(&live);
        let catalog = self
            .contributions
            .publish(self.registry.active_contributions().await?)?;
        let _ = self.catalog_changes.send(catalog.generation);
        Ok(())
    }

    /// Reverse of publishing a generation: stop host.service, dispose Worker,
    /// then drop contribution descriptors and retire any active or unpublished
    /// candidate generations. Enable intent is unchanged.
    pub async fn withdraw_live_generation(&self, plugin_id: &str) -> Result<(), PluginError> {
        let result = {
            let _guard = self.activations.lock_plugin(plugin_id).await;
            self.withdraw_live_generation_locked(plugin_id, Withdrawal::Retire)
                .await
        };
        result.and(self.refresh_live_projections().await)
    }

    pub(super) async fn withdraw_live_generation_locked(
        &self,
        plugin_id: &str,
        action: Withdrawal<'_>,
    ) -> Result<(), PluginError> {
        self.host_services.stop(plugin_id);
        let stopped = self
            .activations
            .deactivate(plugin_id)
            .await
            .map_err(|error| PluginError::registry(error.to_string()));
        self.finish_withdrawal_locked(plugin_id, action, stopped)
            .await
    }

    async fn finish_withdrawal_locked(
        &self,
        plugin_id: &str,
        action: Withdrawal<'_>,
        stopped: Result<bool, PluginError>,
    ) -> Result<(), PluginError> {
        let _delivery = self.activations.lock_delivery(plugin_id).await;
        // Attempt every cleanup step before returning the first error.
        let retired = self.registry.retire_published_generation(plugin_id).await;
        let intent = match action {
            Withdrawal::Retire => Ok(()),
            Withdrawal::Disable => {
                self.registry
                    .set_activation(plugin_id, PluginActivation::Disabled)
                    .await
            }
            Withdrawal::Quarantine(reason) => {
                let quarantined = self.registry.quarantine_plugin(plugin_id, reason).await;
                if quarantined.is_ok() {
                    let _ = self
                        .registry
                        .record_audit(
                            plugin_id,
                            "quarantined",
                            &serde_json::json!({ "reason": reason }),
                        )
                        .await;
                }
                quarantined
            }
        };
        let revoked = self.revoke_mcp_sessions(plugin_id).await;
        stopped.and(retired).and(intent).and(revoked)
    }

    pub(super) async fn live_dependents(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<String>, PluginError> {
        let mut dependents = Vec::new();
        for plugin in self.registry.list_plugins().await? {
            if plugin.activation != PluginActivation::Enabled {
                continue;
            }
            if !self.plugin_is_live(plugin.id()).await? {
                continue;
            }
            let required = plugin_dependencies(&plugin.package)
                .into_iter()
                .any(|dep| dep.required && dep.id == plugin_id);
            if required {
                dependents.push(plugin.id().to_owned());
            }
        }
        Ok(dependents)
    }

    pub(super) async fn withdraw_dependents_only(
        &self,
        plugin_id: &str,
    ) -> Result<(), PluginError> {
        let mut stack = vec![plugin_id.to_owned()];
        let mut order = Vec::new();
        let mut visited = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            order.push(id.clone());
            stack.extend(self.live_dependents(&id).await?);
        }
        for id in order.into_iter().rev() {
            if id != plugin_id {
                self.withdraw_live_generation(&id).await?;
            }
        }
        Ok(())
    }

    /// All publication paths hold the plugin lock. Fail closed if a
    /// previous withdrawal left session grants behind, including on restart.
    async fn publish_generation_locked(
        &self,
        generation: u64,
        package: &PluginPackage,
        grants: &[CapabilityGrant],
    ) -> Result<(), PluginError> {
        let id = package.id.as_str();
        let contributions = descriptors_for_package(package, generation);
        let _delivery = self.activations.lock_delivery(id).await;
        self.revoke_mcp_sessions(id).await?;
        self.registry
            .publish_candidate(id, generation, package, &contributions, grants)
            .await
    }

    /// Serialize a session grant with activation changes. Revalidate the
    /// package after runtime resolution, which can span an update.
    pub async fn lock_mcp_delivery(
        &self,
        plugin: &InstalledPlugin,
    ) -> Option<(tokio::sync::OwnedMutexGuard<()>, u64)> {
        let id = plugin.id();
        let guard = self.activations.lock_delivery(id).await;
        let current = self.registry.plugin(id).await.ok()??;
        if current.activation != PluginActivation::Enabled
            || current.package_digest != plugin.package_digest
        {
            return None;
        }
        Some((guard, self.active_generation(id).await?))
    }

    pub(super) async fn remount_if_ready(&self, plugin_id: &str) -> Result<bool, PluginError> {
        let Some(plugin) = self.registry.plugin(plugin_id).await? else {
            return Ok(false);
        };
        if plugin.activation != PluginActivation::Enabled {
            return Ok(false);
        }
        if self.plugin_is_live(plugin_id).await? {
            return Ok(false);
        }
        if self
            .require_plugin_dependencies(&plugin.package)
            .await
            .is_err()
        {
            return Ok(false);
        }
        if plugin.entrypoints.worker.is_some() {
            let restore = self.worker_restore.read().await.clone();
            let Some(restore) = restore else {
                return Ok(false);
            };
            let grants = candidate_capability_grants(&plugin.package, &[], &[])?;
            self.publish_live_generation(
                plugin_id,
                Some((
                    restore.node_executable.as_path(),
                    grants.as_slice(),
                    restore.broker.clone(),
                )),
            )
            .await
            .map_err(|error| PluginError::registry(error.to_string()))?;
            return Ok(true);
        }
        self.publish_live_generation(plugin_id, None)
            .await
            .map_err(|error| PluginError::registry(error.to_string()))?;
        Ok(true)
    }

    pub(super) async fn reconcile_enabled(&self) -> Result<(), PluginError> {
        let plugins = self.registry.list_plugins().await?;
        for _ in 0..plugins.len().saturating_add(1) {
            let mut progressed = false;
            for plugin in &plugins {
                if self.remount_if_ready(plugin.id()).await? {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        Ok(())
    }

    pub(super) async fn publish_live_generation(
        &self,
        plugin_id: &str,
        worker: Option<(
            &std::path::Path,
            &[CapabilityGrant],
            Arc<dyn CapabilityBroker>,
        )>,
    ) -> Result<(), WorkerHostError> {
        let _plugin_guard = self.activations.lock_plugin(plugin_id).await;
        let plugin = self
            .registry
            .plugin(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            .ok_or_else(|| WorkerHostError::external("plugin_not_found", plugin_id))?;
        self.ensure_plugin_dependencies(&plugin.package).await?;
        if plugin.entrypoints.worker.is_some() {
            self.ensure_runtime_readiness(plugin_id, &plugin.package)
                .await?;
        }
        let generation = self
            .registry
            .create_candidate(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
        let grants = worker
            .as_ref()
            .map(|(_, grants, _)| grants.to_vec())
            .unwrap_or_default();
        let candidate = if let Some((node_executable, _, broker)) = worker {
            match self
                .activations
                .prepare_candidate_at(
                    generation,
                    node_executable,
                    &plugin.package,
                    &grants,
                    broker,
                )
                .await
            {
                Ok(candidate) => Some(candidate),
                Err(error) => {
                    let _ = self
                        .registry
                        .fail_candidate(generation, &error.to_string())
                        .await;
                    return Err(error);
                }
            }
        } else if plugin.entrypoints.worker.is_some() {
            return Err(WorkerHostError::external(
                "plugin_registry_failed",
                "Worker plugins must be enabled through candidate activation",
            ));
        } else {
            Some(self.activations.prepare_lightweight_candidate_at(
                generation,
                &plugin.package,
                &grants,
                Arc::new(crate::DenyCapabilityBroker),
            )?)
        };
        if let Err(error) = self
            .publish_generation_locked(generation, &plugin.package, &grants)
            .await
        {
            if let Some(candidate) = candidate {
                let _ = candidate.discard("activation persistence failed").await;
            }
            let _ = self
                .registry
                .fail_candidate(generation, error.message())
                .await;
            return Err(WorkerHostError::external("plugin_registry_failed", error));
        }
        if let Some(candidate) = candidate {
            if !self
                .verify_plugin_commit_eligible(plugin_id, generation)
                .await
            {
                let _ = candidate
                    .discard("plugin disabled or uninstalled before commit")
                    .await;
                return Err(WorkerHostError::external(
                    "plugin_state_changed",
                    "plugin was disabled or uninstalled before activation commit",
                ));
            }
            let drain = self.activations.commit(candidate).await?;
            self.retire_after_drain(plugin_id.to_owned(), drain);
        }
        if let Some(lease) = self.activations.lease(plugin_id).await {
            self.host_services.start(plugin_id, lease, &plugin.package);
        }
        Ok(())
    }

    pub(super) fn retire_after_drain(
        &self,
        plugin_id: String,
        drain: Option<crate::activation::GenerationDrain>,
    ) {
        let registry = self.registry.clone();
        tokio::spawn(async move {
            if let Some(drain) = drain {
                let generation = drain.generation;
                drain.wait().await;
                let _ = registry.retire_generation(generation).await;
            } else {
                // A restored Host has no old process lease to drain.
                let _ = registry.retire_draining_generations(&plugin_id).await;
            }
        });
    }

    /// The generation currently serving this plugin, if any.
    pub async fn active_generation(&self, plugin_id: &str) -> Option<u64> {
        self.registry
            .active_generation(plugin_id)
            .await
            .ok()
            .flatten()
    }

    pub(super) async fn ensure_plugin_dependencies(
        &self,
        package: &PluginPackage,
    ) -> Result<(), WorkerHostError> {
        for dependency in plugin_dependencies(package) {
            if !dependency.required {
                continue;
            }
            let installed = self
                .registry
                .plugin(&dependency.id)
                .await
                .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
            let Some(installed) = installed else {
                let publisher = dependency.publisher.as_deref().unwrap_or("local");
                return Err(WorkerHostError::external(
                    "dependency_unsatisfied",
                    format!(
                        "required plugin `{}/{}` is not installed",
                        publisher, dependency.id
                    ),
                ));
            };
            if let Some(ref expected_publisher) = dependency.publisher
                && package_publisher(&installed.package) != expected_publisher
            {
                return Err(WorkerHostError::external(
                    "dependency_unsatisfied",
                    format!(
                        "required plugin `{}` is not published by `{}`",
                        dependency.id, expected_publisher
                    ),
                ));
            }
            if installed.activation != PluginActivation::Enabled
                || !self
                    .plugin_is_live(&dependency.id)
                    .await
                    .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            {
                return Err(WorkerHostError::external(
                    "dependency_unsatisfied",
                    format!("required plugin `{}` is not ready", dependency.id),
                ));
            }
            if let Ok(requirement) = semver::VersionReq::parse(&dependency.version_range)
                && let Ok(version) = semver::Version::parse(&installed.version)
                && !requirement.matches(&version)
            {
                return Err(WorkerHostError::external(
                    "dependency_unsatisfied",
                    format!(
                        "plugin `{}` {} does not satisfy {}",
                        dependency.id, installed.version, dependency.version_range
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Computes the topological activation order of all installed plugins based
    /// on declared `dependencies.kind=plugin` edges.
    pub async fn topological_activation_order(&self) -> Result<Vec<String>, PluginError> {
        let plugins = self.registry.list_plugins().await?;
        let mut by_id = BTreeMap::new();
        for plugin in &plugins {
            by_id.insert(plugin.id().to_owned(), plugin);
        }
        let mut visited = BTreeSet::new();
        let mut visiting = BTreeSet::new();
        let mut order = Vec::with_capacity(plugins.len());

        fn visit(
            id: &str,
            by_id: &BTreeMap<String, &InstalledPlugin>,
            visited: &mut BTreeSet<String>,
            visiting: &mut BTreeSet<String>,
            order: &mut Vec<String>,
        ) -> Result<(), PluginError> {
            if visited.contains(id) {
                return Ok(());
            }
            if !visiting.insert(id.to_owned()) {
                return Err(PluginError::dependency_unsatisfied(format!(
                    "cyclic plugin dependency involving `{id}`"
                )));
            }
            if let Some(plugin) = by_id.get(id) {
                for dep in plugin.package.plugin_dependencies() {
                    if by_id.contains_key(&dep.id) {
                        visit(&dep.id, by_id, visited, visiting, order)?;
                    }
                }
            }
            visiting.remove(id);
            visited.insert(id.to_owned());
            order.push(id.to_owned());
            Ok(())
        }

        for id in by_id.keys() {
            visit(id, &by_id, &mut visited, &mut visiting, &mut order)?;
        }
        Ok(order)
    }

    /// Returns all installed plugins that transitively depend on `plugin_id`.
    pub async fn dependent_plugins(&self, plugin_id: &str) -> Result<Vec<String>, PluginError> {
        let plugins = self.registry.list_plugins().await?;
        let mut dependents = Vec::new();
        let mut queue = std::collections::VecDeque::from([plugin_id.to_owned()]);
        let mut seen = BTreeSet::from([plugin_id.to_owned()]);
        while let Some(current) = queue.pop_front() {
            for plugin in &plugins {
                let id = plugin.id().to_owned();
                if seen.contains(&id) {
                    continue;
                }
                if plugin
                    .package
                    .plugin_dependencies()
                    .iter()
                    .any(|dep| dep.required && dep.id == current)
                {
                    seen.insert(id.clone());
                    dependents.push(id.clone());
                    queue.push_back(id);
                }
            }
        }
        Ok(dependents)
    }

    pub(super) async fn auto_satisfy_plugin_dependencies(
        &self,
        package: &PluginPackage,
    ) -> Result<(), WorkerHostError> {
        let mut visited = BTreeSet::from([package.id.as_str().to_owned()]);
        self.auto_satisfy_plugin_dependencies_inner(package, &mut visited)
            .await
    }

    async fn auto_satisfy_plugin_dependencies_inner(
        &self,
        package: &PluginPackage,
        visited: &mut BTreeSet<String>,
    ) -> Result<(), WorkerHostError> {
        for dependency in plugin_dependencies(package) {
            if !dependency.required {
                continue;
            }
            if !visited.insert(dependency.id.clone()) {
                continue;
            }
            let mut installed = self
                .registry
                .plugin(&dependency.id)
                .await
                .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
            if installed.is_none()
                && let Some(monorepo_root) = crate::monorepo_official_plugin_root(&dependency.id)
                && let Ok(mut dep_package) =
                    PluginPackage::inspect(&monorepo_root, crate::PluginSourceKind::Marketplace)
            {
                let publisher = dependency.publisher.as_deref().unwrap_or("dimo");
                dep_package.source.origin =
                    Some(crate::marketplace_listing_url(publisher, &dependency.id));
                dep_package.source.git_ref = Some(dep_package.version.clone());
                dep_package.source.locked = true;
                if let Ok(imported) = self
                    .import(dep_package, ConflictDecision::KeepInstalled)
                    .await
                {
                    installed = Some(imported.plugin);
                }
            }
            if let Some(installed_dep) = installed {
                if let Some(ref expected_publisher) = dependency.publisher
                    && package_publisher(&installed_dep.package) != expected_publisher
                {
                    continue;
                }
                if let Ok(requirement) = semver::VersionReq::parse(&dependency.version_range)
                    && let Ok(version) = semver::Version::parse(&installed_dep.version)
                    && !requirement.matches(&version)
                {
                    continue;
                }
                Box::pin(
                    self.auto_satisfy_plugin_dependencies_inner(&installed_dep.package, visited),
                )
                .await?;
                let is_live = self
                    .plugin_is_live(&dependency.id)
                    .await
                    .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
                if installed_dep.activation != PluginActivation::Enabled || !is_live {
                    if installed_dep.entrypoints.worker.is_none() {
                        self.publish_live_generation(&dependency.id, None).await?;
                        crate::clear_plugin_crashes(&dependency.id);
                    } else if let Some(restore) = self.worker_restore.read().await.clone() {
                        let grants = candidate_capability_grants(&installed_dep.package, &[], &[])
                            .map_err(|error| {
                                WorkerHostError::external("plugin_registry_failed", error)
                            })?;
                        self.publish_live_generation(
                            &dependency.id,
                            Some((
                                restore.node_executable.as_path(),
                                grants.as_slice(),
                                restore.broker.clone(),
                            )),
                        )
                        .await?;
                        crate::clear_plugin_crashes(&dependency.id);
                    } else if installed_dep.runtimes.is_empty() {
                        Box::pin(self.enable_deferred_worker(&dependency.id))
                            .await
                            .map_err(|error| {
                                WorkerHostError::external(error.code(), error.to_string())
                            })?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) async fn require_plugin_dependencies(
        &self,
        package: &PluginPackage,
    ) -> Result<(), PluginError> {
        self.ensure_plugin_dependencies(package)
            .await
            .map_err(|error| {
                if error.code() == "dependency_unsatisfied" {
                    PluginError::dependency_unsatisfied(error.to_string())
                } else {
                    PluginError::registry(error.to_string())
                }
            })
    }

    pub async fn rollback_available(&self, plugin_id: &str) -> Result<bool, PluginError> {
        Ok(self.registry.rollback_package(plugin_id).await?.is_some())
    }

    pub async fn set_enabled(
        &self,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<InstalledPlugin, PluginError> {
        let result = if enabled {
            let plugin = self
                .registry
                .plugin(plugin_id)
                .await?
                .ok_or_else(|| PluginError::not_found(plugin_id))?;
            if plugin.entrypoints.worker.is_some() {
                return Err(PluginError::registry(
                    "Worker plugins must be enabled through candidate activation",
                ));
            }
            let _ = self.auto_satisfy_plugin_dependencies(&plugin.package).await;
            self.require_plugin_dependencies(&plugin.package).await?;
            crate::reset_plugin_quarantine(plugin_id);
            self.publish_live_generation(plugin_id, None)
                .await
                .map_err(|error| PluginError::registry(format!("{}: {error}", error.code())))?;
            crate::clear_plugin_crashes(plugin_id);
            self.reconcile_enabled().await
        } else {
            let dependents = self.withdraw_dependents_only(plugin_id).await;
            let _plugin_guard = self.activations.lock_plugin(plugin_id).await;
            dependents.and(
                self.withdraw_live_generation_locked(plugin_id, Withdrawal::Disable)
                    .await,
            )
        };
        result.and(self.refresh_live_projections().await)?;
        self.registry
            .plugin(plugin_id)
            .await?
            .ok_or_else(|| PluginError::not_found(plugin_id))
    }

    pub async fn activate_candidate(
        &self,
        node_executable: &std::path::Path,
        plugin_id: &str,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<WorkerActivation, WorkerHostError> {
        let _plugin_guard = self.activations.lock_plugin(plugin_id).await;
        let package = self
            .registry
            .plugin(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            .ok_or_else(|| WorkerHostError::external("plugin_not_found", plugin_id))?
            .package;
        self.activations
            .activate_candidate(node_executable, &package, grants, broker)
            .await
    }

    pub async fn activate_and_enable(
        &self,
        node_executable: &std::path::Path,
        plugin_id: &str,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<InstalledPlugin, WorkerHostError> {
        let plugin = self
            .registry
            .plugin(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            .ok_or_else(|| WorkerHostError::external("plugin_not_found", plugin_id))?;
        let _ = self.auto_satisfy_plugin_dependencies(&plugin.package).await;
        self.ensure_plugin_dependencies(&plugin.package).await?;
        let active_matches = match self.activations.lease(plugin_id).await {
            Some(lease) => {
                !lease.is_terminal().await
                    && lease.activation().package_digest == plugin.package_digest
            }
            None => false,
        };
        if active_matches && self.plugin_is_live(plugin_id).await.unwrap_or(false) {
            return Ok(plugin);
        }
        if plugin.entrypoints.worker.is_some() {
            self.remember_worker_restore(node_executable, broker.clone())
                .await;
        }
        let worker =
            plugin
                .entrypoints
                .worker
                .is_some()
                .then_some((node_executable, grants, broker));
        crate::reset_plugin_quarantine(plugin_id);
        self.publish_live_generation(plugin_id, worker).await?;
        crate::clear_plugin_crashes(plugin_id);
        self.reconcile_enabled()
            .await
            .map_err(|error| WorkerHostError::external(error.code(), error))?;
        self.refresh_live_projections()
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
        self.registry
            .plugin(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            .ok_or_else(|| WorkerHostError::external("plugin_not_found", plugin_id))
    }

    pub async fn update_and_activate(
        &self,
        node_executable: &std::path::Path,
        mut package: PluginPackage,
        grants: &[CapabilityGrant],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<InstalledPlugin, WorkerHostError> {
        let digest = crate::digest::package_content_digest_async(package.source.path.clone())
            .await
            .map_err(|error| WorkerHostError::external(error.code(), error))?;
        package.source.update_lock =
            crate::PluginSourceLock::from_source(&package.source, &package.version, &digest);
        let plugin_id = package.id.as_str().to_owned();
        let installed = self
            .registry
            .plugin(&plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            .ok_or_else(|| WorkerHostError::external("plugin_not_found", &plugin_id))?;
        if package_publisher(&installed.package) != package_publisher(&package) {
            return Err(WorkerHostError::external(
                "plugin_id_conflict",
                "candidate publisher does not own the installed plugin identity",
            ));
        }
        if package.entrypoints.worker.is_some() {
            self.remember_worker_restore(node_executable, broker.clone())
                .await;
        }
        let _ = self.auto_satisfy_plugin_dependencies(&package).await;
        {
            let _plugin_guard = self.activations.lock_plugin(&plugin_id).await;
            let current = self
                .registry
                .plugin(&plugin_id)
                .await
                .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
                .ok_or_else(|| WorkerHostError::external("plugin_not_found", &plugin_id))?;
            if package_publisher(&current.package) != package_publisher(&package) {
                return Err(WorkerHostError::external(
                    "plugin_id_conflict",
                    "candidate publisher does not own the installed plugin identity",
                ));
            }
            self.ensure_plugin_dependencies(&package).await?;
            self.ensure_runtime_readiness(&plugin_id, &package).await?;
            crate::reset_plugin_quarantine(&plugin_id);
            let generation = self
                .registry
                .prepare_package_candidate(&package)
                .await
                .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
            let candidate = if package.entrypoints.worker.is_some() {
                match self
                    .activations
                    .prepare_candidate_at(generation, node_executable, &package, grants, broker)
                    .await
                {
                    Ok(candidate) => Some(candidate),
                    Err(error) => {
                        let _ = self
                            .registry
                            .fail_candidate(generation, &error.to_string())
                            .await;
                        return Err(error);
                    }
                }
            } else {
                Some(
                    self.activations
                        .prepare_lightweight_candidate_at(generation, &package, grants, broker)?,
                )
            };
            if let Err(error) = self
                .publish_generation_locked(generation, &package, grants)
                .await
            {
                if let Some(candidate) = candidate {
                    let _ = candidate.discard("candidate publication failed").await;
                }
                let _ = self
                    .registry
                    .fail_candidate(generation, error.message())
                    .await;
                return Err(WorkerHostError::external("plugin_registry_failed", error));
            }
            if let Some(candidate) = candidate {
                if !self
                    .verify_plugin_commit_eligible(&plugin_id, generation)
                    .await
                {
                    let _ = candidate
                        .discard("plugin disabled or uninstalled before commit")
                        .await;
                    return Err(WorkerHostError::external(
                        "plugin_state_changed",
                        "plugin was disabled or uninstalled before activation commit",
                    ));
                }
                let drain = self.activations.commit(candidate).await?;
                self.retire_after_drain(plugin_id.clone(), drain);
            }
            if let Some(lease) = self.activations.lease(&plugin_id).await
                && let Ok(Some(installed)) = self.registry.plugin(&plugin_id).await
            {
                self.host_services
                    .start(&plugin_id, lease, &installed.package);
            }
        }
        // Publication is the commit point. Projection refresh failures must not
        // turn a successful switch into a failed update or revoke its files.
        let plugin = InstalledPlugin {
            package,
            activation: PluginActivation::Enabled,
            package_digest: digest,
        };
        if let Err(error) = self.reconcile_enabled().await {
            tracing::warn!(
                ?error,
                "could not reconcile plugins after update publication"
            );
        }
        if let Err(error) = self.refresh_live_projections().await {
            tracing::warn!(
                ?error,
                "could not refresh plugin projections after update publication"
            );
        }
        Ok(plugin)
    }

    pub async fn rollback_and_activate(
        &self,
        node_executable: &std::path::Path,
        plugin_id: &str,
        selected_permission_ids: &[String],
        broker: Arc<dyn CapabilityBroker>,
    ) -> Result<InstalledPlugin, WorkerHostError> {
        let rollback = self
            .registry
            .rollback_package(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?
            .ok_or_else(|| {
                WorkerHostError::external(
                    "plugin_rollback_unavailable",
                    "No verified rollback package is retained for this plugin",
                )
            })?;
        let published_grants = self
            .registry
            .capability_grants(plugin_id)
            .await
            .map_err(|error| WorkerHostError::external("plugin_registry_failed", error))?;
        let grants = candidate_capability_grants(
            &rollback.package,
            &published_grants,
            selected_permission_ids,
        )
        .map_err(|error| WorkerHostError::external("plugin_permission_consent_required", error))?;
        self.update_and_activate(node_executable, rollback.package, &grants, broker)
            .await
    }
}

#[cfg(test)]
mod lifecycle_serialization_tests {
    use std::{path::Path, sync::Arc};

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;
    use crate::{ConflictDecision, PluginSourceKind, SqlitePluginRegistry};

    async fn sqlite_control_plane() -> (Arc<PluginControlPlane>, sqlx::SqlitePool) {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(":memory:")
                    .foreign_keys(true),
            )
            .await
            .expect("memory sqlite pool");
        for sql in [
            include_str!("../../../db/migrations/20260811010000_plugin_control_plane.sql"),
            include_str!("../../../db/migrations/20260811011000_plugin_runtime_evidence.sql"),
            include_str!("../../../db/migrations/20260814010000_plugin_platform_v4.sql"),
        ] {
            sqlx::raw_sql(sql)
                .execute(&pool)
                .await
                .expect("plugin control schema");
        }
        let registry = Arc::new(SqlitePluginRegistry::new(pool.clone()));
        let control_plane = Arc::new(PluginControlPlane::new(registry));
        (control_plane, pool)
    }

    fn lightweight_pkg(id: &str) -> (tempfile::TempDir, PluginPackage) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("README.md"), "# Lifecycle Test").expect("write readme");
        let pkg = PluginPackage::for_test(
            id,
            "Lifecycle Test",
            "1.0.0",
            PluginSourceKind::Snapshot,
            dir.path(),
        );
        (dir, pkg)
    }

    #[tokio::test]
    async fn mcp_delivery_does_not_wait_for_worker_preparation() {
        let (plane, _) = sqlite_control_plane().await;
        let id = "dev.dimo.delivery";
        let (_dir, package) = lightweight_pkg(id);
        plane
            .import(package, ConflictDecision::Replace)
            .await
            .unwrap();
        let plugin = plane.set_enabled(id, true).await.unwrap();
        let _preparing_worker = plane.activations.lock_plugin(id).await;
        let delivery = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            plane.lock_mcp_delivery(&plugin),
        )
        .await
        .expect("worker preparation blocked a prompt");
        assert!(delivery.is_some());
        drop(_preparing_worker);
        let mut disable = Box::pin(plane.set_enabled(id, false));
        // A grant in progress must finish before the persisted withdrawal.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut disable)
                .await
                .is_err()
        );
        assert!(plane.active_generation(id).await.is_some());
        drop(delivery);
        disable.await.unwrap();
        assert!(plane.lock_mcp_delivery(&plugin).await.is_none());
    }

    #[tokio::test]
    async fn failed_worker_stop_still_retires_and_revokes() {
        let plane = PluginControlPlane::new(Arc::new(InMemoryPluginRegistry::default()))
            .with_session_binding_revoker(|_| async { Ok(1) });
        let id = "dev.dimo.stop";
        let (_dir, package) = lightweight_pkg(id);
        plane
            .import(package, ConflictDecision::Replace)
            .await
            .unwrap();
        plane.set_enabled(id, true).await.unwrap();
        let before = plane.audit_events(id).await.unwrap().len();
        let _guard = plane.activations.lock_plugin(id).await;
        let result = plane
            .finish_withdrawal_locked(
                id,
                Withdrawal::Retire,
                Err(PluginError::registry("stop failed")),
            )
            .await;
        assert_eq!(result.unwrap_err().message(), "stop failed");
        assert!(plane.active_generation(id).await.is_none());
        let events = plane.audit_events(id).await.unwrap();
        assert_eq!(events[before].event, "conversation.binding.revoked");
    }

    #[tokio::test]
    async fn withdraw_retires_unpublished_candidate_rows_and_prevents_stale_publish() {
        let (control_plane, pool) = sqlite_control_plane().await;
        let (_dir, pkg) = lightweight_pkg("dimo.candidate-retire");
        control_plane
            .import(pkg.clone(), ConflictDecision::Replace)
            .await
            .expect("import plugin");

        // Create an unpublished candidate generation simulating an in-flight activation.
        let stale_gen = control_plane
            .registry
            .create_candidate("dimo.candidate-retire")
            .await
            .expect("create candidate");

        // Withdrawing the plugin must retire even unpublished 'candidate' rows.
        control_plane
            .withdraw_live_generation("dimo.candidate-retire")
            .await
            .expect("withdraw live generation");

        let remaining_candidates: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM plugin_generations_v4
             WHERE plugin_id = 'dimo.candidate-retire' AND state = 'candidate'",
        )
        .fetch_one(&pool)
        .await
        .expect("count candidate rows");
        assert_eq!(
            remaining_candidates, 0,
            "retire_published_generation must clean up unpublished candidate rows"
        );

        // Attempting to publish the retired candidate must fail.
        let contributions = descriptors_for_package(&pkg, stale_gen);
        let publish_err = control_plane
            .registry
            .publish_candidate(
                "dimo.candidate-retire",
                stale_gen,
                &pkg,
                &contributions,
                &[],
            )
            .await
            .expect_err("retired candidate must not be publishable");
        assert!(publish_err.message().contains("no longer publishable"));
    }

    #[tokio::test]
    async fn lazy_activation_serialized_with_disable_does_not_commit_disabled_plugin() {
        let (control_plane, _pool) = sqlite_control_plane().await;
        let (_dir, pkg) = lightweight_pkg("dimo.lazy-vs-disable");
        control_plane
            .import(pkg, ConflictDecision::Replace)
            .await
            .expect("import plugin");
        control_plane
            .remember_worker_restore(Path::new("node"), Arc::new(crate::DenyCapabilityBroker))
            .await;
        control_plane
            .set_enabled("dimo.lazy-vs-disable", true)
            .await
            .expect("enable plugin");

        // Drop the in-memory host so the next activation_lease must lazily activate.
        control_plane
            .deactivate_worker("dimo.lazy-vs-disable")
            .await
            .expect("deactivate worker");
        assert!(
            control_plane
                .activations
                .lease("dimo.lazy-vs-disable")
                .await
                .is_none()
        );

        // Hold the per-plugin lock to simulate an in-flight disable/uninstall while
        // activation_lease attempts to lazily activate the same plugin.
        let guard = control_plane
            .activations
            .lock_plugin("dimo.lazy-vs-disable")
            .await;
        let cp_clone = Arc::clone(&control_plane);
        let lazy_task =
            tokio::spawn(async move { cp_clone.activation_lease("dimo.lazy-vs-disable").await });
        tokio::task::yield_now().await;
        assert!(
            !lazy_task.is_finished(),
            "activation_lease must wait on the shared per-plugin serialization lock"
        );

        // Transition plugin to disabled and retire generation before releasing lock.
        control_plane
            .registry
            .retire_published_generation("dimo.lazy-vs-disable")
            .await
            .expect("retire generation");
        control_plane
            .registry
            .set_activation("dimo.lazy-vs-disable", PluginActivation::Disabled)
            .await
            .expect("disable plugin");
        drop(guard);

        let lease = lazy_task.await.expect("lazy_task join");
        assert!(
            lease.is_none(),
            "lazy activation must not commit a disabled plugin"
        );
        assert!(
            control_plane
                .activations
                .lease("dimo.lazy-vs-disable")
                .await
                .is_none(),
            "no active lease should exist for a disabled plugin"
        );
    }
}

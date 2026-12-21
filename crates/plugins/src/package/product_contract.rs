use std::{
    fs,
    io::Write as _,
    path::{Component, Path, PathBuf},
};

use serde_json::{Map, Value};
use utils::{skill_locale::localized_skill_file, ui_locale::UiLocale};

use super::{
    INTEGRATION_KIND_WORKFLOW_BINDING,
    contributions::app_content_documents,
    model::{
        InvocationDefinition, PluginContentDocument, PluginContentIndex, PluginPackage,
        PluginProductDetail,
    },
};
use crate::PluginError;

const MAX_CONTENT_BYTES: u64 = 16 * 1024 * 1024;

impl PluginPackage {
    /// The file to read for `locale` in place of `path` when it belongs to a
    /// Skill or workflow that ships a folder for that language.
    pub(crate) fn localized_skill_path(&self, path: &Path, locale: UiLocale) -> PathBuf {
        let workflows = self
            .content_index
            .items
            .iter()
            .filter(|item| item.kind == "workflow")
            .map(|item| item.path.as_str());
        self.skills
            .iter()
            .map(|skill| skill.path.as_str())
            .chain(workflows)
            .filter_map(|file| Some(self.source.path.join(Path::new(file).parent()?)))
            .find(|skill_dir| path.starts_with(skill_dir))
            .map_or_else(
                || path.to_path_buf(),
                |skill_dir| localized_skill_file(&skill_dir, path, locale),
            )
    }

    /// Invocations with the label and prompt from the `locale` folder beside
    /// their workflow resource. Installed packages keep the base text, so this
    /// runs on every read. An unusable translation falls back to the base text.
    pub fn localized_invocations(&self, locale: UiLocale) -> Vec<InvocationDefinition> {
        self.invocations
            .iter()
            .map(|invocation| {
                let mut invocation = invocation.clone();
                if let Some((label, prompt)) = self.translated_workflow(&invocation.id, locale) {
                    invocation.label = label;
                    invocation.prompt = prompt;
                }
                invocation
            })
            .collect()
    }

    fn translated_workflow(&self, id: &str, locale: UiLocale) -> Option<(String, String)> {
        let resource = self
            .manifest
            .get("integrations")?
            .as_array()?
            .iter()
            .find(|item| {
                item["kind"] == INTEGRATION_KIND_WORKFLOW_BINDING && item["id"].as_str() == Some(id)
            })?
            .get("resource")?
            .as_str()?;
        let base = checked_package_path(self.content_root(), resource).ok()?;
        let path = localized_skill_file(base.parent()?, &base, locale);
        if path == base || fs::metadata(&path).ok()?.len() > MAX_CONTENT_BYTES {
            return None;
        }
        let workflow: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
        let prompt = workflow["promptBlocks"]
            .as_array()?
            .iter()
            .map(|block| block["text"].as_str())
            .collect::<Option<Vec<_>>>()?
            .join("\n");
        let label = workflow["label"].as_str()?;
        if label.trim().is_empty() || prompt.trim().is_empty() {
            return None;
        }
        Some((label.to_owned(), prompt))
    }

    pub fn product_detail(&self) -> Result<PluginProductDetail, PluginError> {
        self.product_detail_in(UiLocale::current())
    }

    fn product_detail_in(&self, locale: UiLocale) -> Result<PluginProductDetail, PluginError> {
        let root = self.source.path.as_path();
        let readme = match checked_package_path(root, &self.readme_path) {
            Ok(path) => fs::read_to_string(path)
                .map_err(|error| PluginError::io("read Plugin README", error))?,
            Err(_) if self.api_version == "2.0" => self.summary.clone(),
            Err(error) => return Err(error),
        };
        let mut contents = Vec::with_capacity(self.content_index.items.len());
        for item in &self.content_index.items {
            let path = self.localized_skill_path(&checked_package_path(root, &item.path)?, locale);
            if fs::metadata(&path)
                .map_err(|error| PluginError::io("inspect Plugin content", error))?
                .len()
                > MAX_CONTENT_BYTES
            {
                return Err(PluginError::invalid_manifest(format!(
                    "Plugin content exceeds 16 MiB: {}",
                    item.path
                )));
            }
            contents.push(PluginContentDocument {
                path: item.path.clone(),
                kind: item.kind.clone(),
                title: item.title.clone(),
                content: fs::read_to_string(path)
                    .map_err(|error| PluginError::io("read Plugin content", error))?,
            });
        }
        contents.extend(app_content_documents(&self.app));
        Ok(PluginProductDetail {
            summary: self.summary.clone(),
            readme: strip_readme_frontmatter(&readme).to_owned(),
            contents,
            config: self.read_config()?,
            config_schema: self
                .config_schema
                .clone()
                .unwrap_or_else(|| serde_json::json!({ "type": "object" })),
        })
    }

    pub(super) fn read_config(&self) -> Result<Value, PluginError> {
        if !self.source.path.join("config.json").is_file() {
            return Ok(self.config.clone());
        }
        let source = fs::read_to_string(checked_package_path(&self.source.path, "config.json")?)
            .map_err(|error| PluginError::io("read Plugin config", error))?;
        let config: Value = serde_json::from_str(&source).map_err(|error| {
            PluginError::invalid_manifest(format!("invalid config.json: {error}"))
        })?;
        if !config.is_object() {
            return Err(PluginError::invalid_manifest(
                "root config.json must be a JSON object",
            ));
        }
        if let Some(schema) = &self.config_schema {
            validate_config_value(schema, &config, "config")?;
        }
        Ok(config)
    }

    pub fn adopt_installed_config(&self, previous: &Value) -> Result<Value, PluginError> {
        let Some(schema) = &self.config_schema else {
            return if previous.is_object() {
                Ok(previous.clone())
            } else {
                Ok(self.config.clone())
            };
        };
        adopt_config_value(schema, previous, &self.config, "config")
    }

    pub fn write_adopted_config(&self, previous: Value) -> Result<(), PluginError> {
        self.write_config(self.adopt_installed_config(&previous)?)
    }

    pub fn write_config(&self, config: Value) -> Result<(), PluginError> {
        if !config.is_object() {
            return Err(PluginError::invalid_manifest(
                "Plugin config must be a JSON object",
            ));
        }
        if let Some(schema) = &self.config_schema {
            validate_config_value(schema, &config, "config")?;
        }
        let path = self.source.path.join("config.json");
        let parent = path.parent().ok_or_else(|| {
            PluginError::invalid_manifest("Plugin config path has no parent directory")
        })?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| PluginError::io("create Plugin config transaction", error))?;
        serde_json::to_writer_pretty(&mut temporary, &config)
            .map_err(|error| PluginError::invalid_manifest(error.to_string()))?;
        temporary
            .write_all(b"\n")
            .map_err(|error| PluginError::io("write Plugin config", error))?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| PluginError::io("sync Plugin config", error))?;
        temporary
            .persist(path)
            .map_err(|error| PluginError::io("publish Plugin config", error.error))?;
        Ok(())
    }
}

pub(crate) fn checked_package_path(root: &Path, relative: &str) -> Result<PathBuf, PluginError> {
    if !safe_relative_path(relative) {
        return Err(PluginError::invalid_manifest(format!(
            "unsafe package path `{relative}`"
        )));
    }
    let path = root.join(relative);
    if !path.is_file() {
        return Err(PluginError::invalid_manifest(format!(
            "missing package file `{relative}`"
        )));
    }
    Ok(path)
}

pub(super) fn safe_relative_path(path: &str) -> bool {
    !Path::new(path).is_absolute()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

pub(super) fn read_product_contract(
    root: &Path,
    object: &Map<String, Value>,
    readme_path: &str,
) -> Result<(String, PluginContentIndex, Value, Option<Value>), PluginError> {
    let api_ver = object
        .get("apiVersion")
        .and_then(Value::as_str)
        .unwrap_or("1.0");
    if readme_path != "README.md" {
        return Err(PluginError::invalid_manifest(
            "v4 product plugins require root README.md",
        ));
    }
    let summary = if api_ver == "2.0" && !root.join(readme_path).is_file() {
        object
            .get("description")
            .and_then(Value::as_str)
            .or_else(|| object.get("name").and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned()
    } else {
        let readme = fs::read_to_string(checked_package_path(root, readme_path)?)
            .map_err(|error| PluginError::io("read Plugin README", error))?;
        match read_readme_summary(&readme) {
            Ok(summary) => summary,
            Err(_) if api_ver == "2.0" => object
                .get("description")
                .and_then(Value::as_str)
                .or_else(|| object.get("name").and_then(Value::as_str))
                .unwrap_or_default()
                .to_owned(),
            Err(err) => return Err(err),
        }
    };

    let content_index = match object.get("content").and_then(Value::as_object) {
        Some(content) => {
            if content.get("root").and_then(Value::as_str) != Some("contents") {
                return Err(PluginError::invalid_manifest(
                    "v4 product content root must be `contents`",
                ));
            }
            let index_path = content
                .get("index")
                .and_then(Value::as_str)
                .ok_or_else(|| PluginError::invalid_manifest("content.index is required"))?;
            let content_index: PluginContentIndex = serde_json::from_str(
                &fs::read_to_string(checked_package_path(root, index_path)?)
                    .map_err(|error| PluginError::io("read Plugin content index", error))?,
            )
            .map_err(|error| PluginError::invalid_manifest(error.to_string()))?;
            if content_index.schema_version != 1 {
                return Err(PluginError::invalid_manifest(
                    "unsupported content index version",
                ));
            }
            for item in &content_index.items {
                if !item.path.starts_with("contents/")
                    || checked_package_path(root, &item.path).is_err()
                {
                    return Err(PluginError::invalid_manifest(format!(
                        "content index path is missing or outside contents: `{}`",
                        item.path
                    )));
                }
            }
            content_index
        }
        None if api_ver == "2.0" => PluginContentIndex {
            schema_version: 1,
            items: Vec::new(),
        },
        None => {
            return Err(PluginError::invalid_manifest(
                "v4 product plugins require `content`",
            ));
        }
    };

    let config: Value = if api_ver == "2.0" && !root.join("config.json").is_file() {
        serde_json::json!({})
    } else {
        let parsed: Value = serde_json::from_str(
            &fs::read_to_string(checked_package_path(root, "config.json")?)
                .map_err(|error| PluginError::io("read Plugin config", error))?,
        )
        .map_err(|error| PluginError::invalid_manifest(format!("invalid config.json: {error}")))?;
        if !parsed.is_object() {
            return Err(PluginError::invalid_manifest(
                "root config.json must be a JSON object",
            ));
        }
        parsed
    };
    let config_schema = object
        .get("config")
        .and_then(Value::as_object)
        .and_then(|config| config.get("schema"))
        .cloned()
        .or_else(|| {
            (api_ver == "2.0")
                .then(|| object.get("settingsSchema").cloned())
                .flatten()
        });
    let config_schema = match config_schema {
        Some(schema) => schema,
        None if api_ver == "2.0" => serde_json::json!({ "type": "object" }),
        None => {
            return Err(PluginError::invalid_manifest(
                "v4 product plugins require `config.schema`",
            ));
        }
    };
    validate_config_value(&config_schema, &config, "config")?;
    Ok((summary, content_index, config, Some(config_schema)))
}

fn read_readme_summary(readme: &str) -> Result<String, PluginError> {
    let mut lines = readme.lines();
    if lines.next() != Some("---") {
        return Err(PluginError::invalid_manifest(
            "README.md must start with a frontmatter summary tag",
        ));
    }
    let mut summary = None;
    for line in &mut lines {
        if line == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("summary:") {
            summary = Some(value.trim().trim_matches(['\'', '"']).to_owned());
        }
    }
    let summary = summary.filter(|value| !value.is_empty()).ok_or_else(|| {
        PluginError::invalid_manifest("README.md requires a non-empty `summary` tag")
    })?;
    if summary.len() > 200 || summary.contains(['\n', '\r']) {
        return Err(PluginError::invalid_manifest(
            "README.md summary must be one sentence of at most 200 characters",
        ));
    }
    Ok(summary)
}

fn strip_readme_frontmatter(readme: &str) -> &str {
    readme
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n").map(|(_, body)| body))
        .unwrap_or(readme)
}

fn adopt_config_value(
    schema: &Value,
    previous: &Value,
    defaults: &Value,
    path: &str,
) -> Result<Value, PluginError> {
    if validate_config_value(schema, previous, path).is_ok() {
        return Ok(previous.clone());
    }

    let schema_object = schema
        .as_object()
        .ok_or_else(|| PluginError::invalid_manifest("config schema must be an object"))?;
    match schema_object.get("type").and_then(Value::as_str) {
        Some("object") => {
            let mut adopted = match defaults {
                Value::Object(map) => map.clone(),
                _ => Map::new(),
            };
            let properties = schema_object.get("properties").and_then(Value::as_object);
            let additional_properties = schema_object
                .get("additionalProperties")
                .and_then(Value::as_bool)
                != Some(false);
            if let Some(previous) = previous.as_object() {
                for (name, value) in previous {
                    if let Some(property_schema) =
                        properties.and_then(|properties| properties.get(name))
                    {
                        let property_default = defaults
                            .as_object()
                            .and_then(|defaults| defaults.get(name))
                            .cloned()
                            .unwrap_or(Value::Null);
                        adopted.insert(
                            name.clone(),
                            adopt_config_value(
                                property_schema,
                                value,
                                &property_default,
                                &format!("{path}.{name}"),
                            )?,
                        );
                    } else if additional_properties {
                        adopted.insert(name.clone(), value.clone());
                    }
                }
            }
            let adopted = Value::Object(adopted);
            validate_config_value(schema, &adopted, path)?;
            Ok(adopted)
        }
        _ if validate_config_value(schema, defaults, path).is_ok() => Ok(defaults.clone()),
        _ => Err(PluginError::invalid_manifest(format!(
            "{path} from the previous installation is incompatible with the updated schema"
        ))),
    }
}

fn validate_config_value(schema: &Value, value: &Value, path: &str) -> Result<(), PluginError> {
    let schema = schema
        .as_object()
        .ok_or_else(|| PluginError::invalid_manifest("config schema must be an object"))?;
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        return Err(PluginError::invalid_manifest(format!(
            "{path} is not one of the allowed values"
        )));
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("object") => {
            let object = value.as_object().ok_or_else(|| {
                PluginError::invalid_manifest(format!("{path} must be an object"))
            })?;
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for name in required.iter().filter_map(Value::as_str) {
                    if !object.contains_key(name) {
                        return Err(PluginError::invalid_manifest(format!(
                            "{path}.{name} is required"
                        )));
                    }
                }
            }
            let properties = schema.get("properties").and_then(Value::as_object);
            if schema.get("additionalProperties").and_then(Value::as_bool) == Some(false)
                && let Some(name) = object.keys().find(|name| {
                    properties.is_none_or(|properties| !properties.contains_key(*name))
                })
            {
                return Err(PluginError::invalid_manifest(format!(
                    "unknown config field `{name}`"
                )));
            }
            if let Some(properties) = properties {
                for (name, property_schema) in properties {
                    if let Some(property) = object.get(name) {
                        validate_config_value(
                            property_schema,
                            property,
                            &format!("{path}.{name}"),
                        )?;
                    }
                }
            }
        }
        Some("string") if !value.is_string() => {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be a string"
            )));
        }
        Some("boolean") if !value.is_boolean() => {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be a boolean"
            )));
        }
        Some("integer") if value.as_i64().is_none() && value.as_u64().is_none() => {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be an integer"
            )));
        }
        Some("number") if !value.is_number() => {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be a number"
            )));
        }
        Some("array") if !value.is_array() => {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be an array"
            )));
        }
        Some("null") if !value.is_null() => {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be null"
            )));
        }
        _ => {}
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
            && number < minimum
        {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be at least {minimum}"
            )));
        }
        if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
            && number > maximum
        {
            return Err(PluginError::invalid_manifest(format!(
                "{path} must be at most {maximum}"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod locale_tests {
    use super::*;
    use crate::PluginSourceKind;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn package(root: &Path) -> PluginPackage {
        for (path, text) in [
            (
                ".dimo-plugin/plugin.json",
                r#"{
                  "manifestVersion":4,"apiVersion":"1.0",
                  "id":"dev.dimo.docs","publisher":"dev.dimo","name":"Docs","version":"1.0.0",
                  "readme":"README.md",
                  "config":{"schema":{"type":"object"}},
                  "content":{"root":"contents","index":".dimo-plugin/content.index.json"},
                  "engines":{"dimo":">=0.1.3 <1.0.0","pluginSdk":"^1.0.0"},
                  "integrations":[
                    {"id":"docs","kind":"content.skill","resource":"contents/skills/docs"},
                    {"id":"create","kind":"workflow.binding","resource":"contents/workflows/create/workflow.json"}
                  ]
                }"#,
            ),
            ("config.json", "{}"),
            ("README.md", "---\nsummary: Work with docs.\n---\n# Docs\n"),
            (
                ".dimo-plugin/content.index.json",
                r#"{"schemaVersion":1,"items":[
                  {"path":"contents/skills/docs/SKILL.md","kind":"skill","title":"Docs"},
                  {"path":"contents/workflows/create/workflow.json","kind":"workflow","title":"Create"}
                ]}"#,
            ),
            (
                "contents/skills/docs/SKILL.md",
                "---\nname: docs\ndescription: Docs.\n---\nEnglish",
            ),
            (
                "contents/skills/docs/locales/zh-CN/SKILL.md",
                "---\nname: docs\ndescription: 文档。\n---\n中文",
            ),
            (
                "contents/workflows/create/workflow.json",
                r#"{"label":"Create","entrypoints":["action"],"promptBlocks":[{"type":"text","text":"Create it."}]}"#,
            ),
            (
                "contents/workflows/create/locales/zh-CN/workflow.json",
                r#"{"label":"创建","entrypoints":["action"],"promptBlocks":[{"type":"text","text":"创建文档。"}]}"#,
            ),
        ] {
            write(root.join(path), text);
        }
        PluginPackage::inspect(root, PluginSourceKind::Snapshot).unwrap()
    }

    fn workflow_text(package: &PluginPackage, locale: UiLocale) -> (String, String) {
        let invocation = package.localized_invocations(locale).remove(0);
        (invocation.label, invocation.prompt)
    }

    #[test]
    fn detail_and_workflows_follow_the_language() {
        let root = tempfile::tempdir().unwrap();
        let package = package(root.path());
        for (locale, skill, label, prompt) in [
            (UiLocale::En, "English", "Create", "Create it."),
            (UiLocale::ZhCn, "中文", "创建", "创建文档。"),
        ] {
            let detail = package.product_detail_in(locale).unwrap();
            assert!(detail.contents[0].content.ends_with(skill));
            assert!(detail.contents[1].content.contains(prompt));
            assert_eq!(
                workflow_text(&package, locale),
                (label.to_owned(), prompt.to_owned())
            );
        }
    }

    #[test]
    fn incomplete_or_oversized_translation_keeps_the_whole_base_workflow() {
        let root = tempfile::tempdir().unwrap();
        let package = package(root.path());
        let path = root
            .path()
            .join("contents/workflows/create/locales/zh-CN/workflow.json");
        let expected = workflow_text(&package, UiLocale::En);
        for text in [
            r#"{"label":"创建","promptBlocks":[{"text":"部分"},{}]}"#,
            r#"{"label":"创建","promptBlocks":[]}"#,
            r#"{"label":"","promptBlocks":[{"text":"创建"}]}"#,
        ] {
            write(path.clone(), text);
            assert_eq!(workflow_text(&package, UiLocale::ZhCn), expected);
        }
        let mut text = r#"{"label":"创建","promptBlocks":[{"text":"创建"}]}"#.to_owned();
        text.push_str(&" ".repeat(16 * 1024 * 1024));
        write(path, &text);
        assert_eq!(workflow_text(&package, UiLocale::ZhCn), expected);
    }

    #[test]
    fn a_broken_workflow_translation_falls_back_to_the_base_text() {
        let root = tempfile::tempdir().unwrap();
        let package = package(root.path());
        write(
            root.path()
                .join("contents/workflows/create/locales/zh-CN/workflow.json"),
            "{",
        );
        assert_eq!(
            workflow_text(&package, UiLocale::ZhCn),
            ("Create".to_owned(), "Create it.".to_owned())
        );
    }
}

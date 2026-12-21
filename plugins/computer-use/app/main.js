import { Suspense, createElement, lazy, useMemo } from 'react';

const LazyComputerUseSurface = lazy(() => import('../src/views/view'));

function createComputerUseSurfaceComponent(ctx, defaultSurfaceId, defaultSlot) {
  return function ComputerUseSurfaceAdapter(props = {}) {
    const surfaceId =
      typeof props.surfaceId === 'string' && props.surfaceId
        ? props.surfaceId
        : defaultSurfaceId;
    const slot =
      typeof props.slot === 'string' && props.slot ? props.slot : defaultSlot;
    const workspaceId =
      typeof props.workspaceId === 'string' ? props.workspaceId : null;
    const projectId =
      typeof props.projectId === 'string' ? props.projectId : null;
    const environment = useMemo(
      () => ({
        pluginId: ctx.pluginId,
        surfaceId,
        slot,
        workspaceId,
        projectId,
        windowLabel: null,
        invoke: (handler, input) => ctx.worker.invoke(handler, input ?? {}),
      }),
      [projectId, slot, surfaceId, workspaceId]
    );
    return createElement(
      Suspense,
      { fallback: null },
      createElement(LazyComputerUseSurface, { environment })
    );
  };
}

export default {
  apiVersion: '2.0',
  id: 'dimo-plugin-computer-use',
  activate(ctx) {
    const ComputerUseSettingsComponent = createComputerUseSurfaceComponent(
      ctx,
      'computer-use',
      'app.settings.page'
    );

    ctx.ui.registerSettingsPage({
      id: 'computer-use',
      title: /^zh\b/i.test(document.documentElement.lang)
        ? '电脑控制'
        : 'Computer Use',
      icon: 'terminal',
      component: ComputerUseSettingsComponent,
    });

    ctx.ui.registerCommand({
      id: 'dimo.computer-use.emergency-stop',
      title: 'Computer Use: Emergency Stop',
      category: 'Computer Use',
      icon: 'monitor',
      shortcut: 'Ctrl+Alt+Escape',
      handler: async () => {
        ctx.events.emit('computer-use:emergency-stop');
        try {
          await ctx.worker.invoke('surface.createSession', {
            rpcMethod: 'computer.stop',
            rpcParams: {},
          });
        } catch {
          // Daemon may not be running in headless/offline sessions.
        }
      },
    });

    ctx.ui.registerSlashCommand({
      name: 'computer-use',
      description: 'Inspect or automate a desktop application window',
      prompt:
        'Use the Computer Use accessibility snapshot and window tools to:',
    });

    ctx.services.provide('dimo.computer-use', {
      emergencyStopHotkey: 'Ctrl+Alt+Escape',
      async emergencyStop() {
        ctx.events.emit('computer-use:emergency-stop');
        try {
          await ctx.worker.invoke('surface.createSession', {
            rpcMethod: 'computer.stop',
            rpcParams: {},
          });
        } catch {
          // Ignore when daemon is inactive.
        }
        return { stopped: true };
      },
    });
  },
};

import React from 'react';
import { afterAll, afterEach, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

const paths = ['@tauri-apps/api/core', '@tauri-apps/api/event', '@tauri-apps/plugin-os', '../../src/contexts/OnboardingContext', '../../src/components/onboarding/OnboardingContainer'];
const originals = await Promise.all(paths.map(async path => [path, { ...await import(path) }] as const));
afterAll(() => { for (const [path, exports] of originals) mock.module(path, () => exports); });
const calls: Array<[string, unknown]> = [];
const invoke = mock(async (command: string, args?: unknown) => { calls.push([command, args]); if (command === 'get_openrouter_models') return []; return null; });
mock.module('@tauri-apps/api/core', () => ({ invoke }));
const listeners: Record<string, (event: { payload: any }) => void> = {};
mock.module('@tauri-apps/api/event', () => ({ listen: async (name: string, cb: (event: { payload: any }) => void) => { listeners[name] = cb; return () => {}; } }));
let os = 'macos';
mock.module('@tauri-apps/plugin-os', () => ({ platform: () => os }));
const goNext = mock(() => {}), goPrevious = mock(() => {}), setSetupMode = mock((_mode: string) => {});
const ensureDatabaseReady = mock(async () => { calls.push(['database_ready', undefined]); return true; }), cancelAndDeleteLocalDownloads = mock(async () => {});
const context = { goNext, goPrevious, goToStep: mock(() => {}), setSetupMode, ensureDatabaseReady, cancelAndDeleteLocalDownloads, completeOnboarding: mock(async () => {}), selectedSummaryModel: 'qwen3.5:4b', recommendedSummaryModel: 'qwen3.5:4b', parakeetDownloaded: false, summaryModelDownloaded: false, setParakeetDownloaded: mock(() => {}), setSummaryModelDownloaded: mock(() => {}), setSummaryDownloadCancelled: mock(() => {}), startBackgroundDownloads: mock(async () => {}) };
mock.module('../../src/contexts/OnboardingContext', () => ({ useOnboarding: () => context }));
mock.module('../../src/components/onboarding/OnboardingContainer', () => ({ OnboardingContainer: ({ children }: { children: React.ReactNode }) => <div>{children}</div> }));
const { SetupOverviewStep } = await import('../../src/components/onboarding/steps/SetupOverviewStep');
const { CloudApiSetupStep } = await import('../../src/components/onboarding/steps/CloudApiSetupStep');
const { DownloadProgressStep } = await import('../../src/components/onboarding/steps/DownloadProgressStep');
let renderer: ReactTestRenderer;
afterEach(async () => { if (renderer) await act(async () => renderer.unmount()); calls.length = 0; goNext.mockClear(); setSetupMode.mockClear(); cancelAndDeleteLocalDownloads.mockClear(); });
function textContent(node: any): string { return typeof node === 'string' ? node : (node.children || []).map(textContent).join(''); }
function button(label: string) { return renderer.root.findAllByType('button').find(node => textContent(node).includes(label))!; }

test('setup defaults to cloud and does not download models', async () => {
  await act(async () => { renderer = create(<SetupOverviewStep />); });
  expect(JSON.stringify(renderer.toJSON())).toContain('0 MB disk');
  await act(async () => button('Set Up Cloud APIs').props.onClick());
  expect(setSetupMode).toHaveBeenCalledWith('cloud'); expect(goNext).toHaveBeenCalled();
  expect(calls.some(([name]) => name.includes('download_model'))).toBe(false);
});

test('cloud setup waits for cleanup and saves shared OpenRouter key', async () => {
  await act(async () => { renderer = create(<CloudApiSetupStep />); });
  const input = renderer.root.findAllByType('input').find(node => node.props.placeholder === 'sk-or-v1-...')!;
  await act(async () => input.props.onChange({ target: { value: 'test-key' } }));
  await act(async () => button('Save & Continue').props.onClick());
  expect(ensureDatabaseReady).toHaveBeenCalled(); expect(cancelAndDeleteLocalDownloads).toHaveBeenCalled();
  expect(calls.findIndex(([name]) => name === 'database_ready')).toBeLessThan(calls.findIndex(([name]) => name === 'api_save_transcript_config'));
  expect(calls.findIndex(([name]) => name === 'database_ready')).toBeLessThan(calls.findIndex(([name]) => name === 'api_save_model_config'));
  expect(calls).toContainEqual(['api_save_transcript_config', { provider: 'openrouter', model: 'microsoft/mai-transcribe-2.5', apiKey: 'test-key' }]);
  expect(calls).toContainEqual(['api_save_model_config', { provider: 'openrouter', model: 'google/gemini-2.5-flash', whisperModel: 'large-v3', apiKey: 'test-key', ollamaEndpoint: null }]);
});

test('local downloads can be cancelled and switched to cloud', async () => {
  await act(async () => { renderer = create(<DownloadProgressStep />); });
  expect(renderer.root.findAllByType('button').filter(node => textContent(node).includes('Cancel & delete'))).toHaveLength(2);
  await act(async () => { listeners['parakeet-model-download-progress']({ payload: { modelName: 'parakeet-tdt-0.6b-v3-int8', status: 'cancelled', progress: 0 } }); });
  expect(JSON.stringify(renderer.toJSON())).toContain('Continue (requires Transcription Engine)');
  await act(async () => button('Use Cloud APIs instead (0 MB)').props.onClick());
  expect(cancelAndDeleteLocalDownloads).toHaveBeenCalled(); expect(setSetupMode).toHaveBeenCalledWith('cloud');
});

test('cancel buttons remove both partial models and ignore late progress', async () => {
  await act(async () => { renderer = create(<DownloadProgressStep />); });
  await act(async () => { await renderer.root.findAllByType('button').filter(node => textContent(node).includes('Cancel & delete'))[0].props.onClick(); });
  await act(async () => { await button('Cancel & delete').props.onClick(); });
  expect(calls).toContainEqual(['parakeet_cancel_download', { modelName: 'parakeet-tdt-0.6b-v3-int8' }]);
  expect(calls).toContainEqual(['parakeet_delete_corrupted_model', { modelName: 'parakeet-tdt-0.6b-v3-int8' }]);
  expect(calls).toContainEqual(['builtin_ai_cancel_download', { modelName: 'qwen3.5:4b' }]);
  expect(calls).toContainEqual(['builtin_ai_delete_model', { modelName: 'qwen3.5:4b' }]);
  await act(async () => {
    listeners['parakeet-model-download-progress']({ payload: { modelName: 'parakeet-tdt-0.6b-v3-int8', status: 'downloading', progress: 25 } });
    listeners['builtin-ai-download-progress']({ payload: { model: 'qwen3.5:4b', status: 'downloading', progress: 25 } });
  });
  expect(renderer.root.findAllByType('button').filter(node => textContent(node).includes('Cancel & delete'))).toHaveLength(0);
  expect(JSON.stringify(renderer.toJSON())).not.toContain('animate-spin');
});

for (const [component, label] of [[SetupOverviewStep, 'Skip setup'], [CloudApiSetupStep, 'Skip for now']] as const) {
  for (const platform of ['macos', 'linux']) {
    test(`${component.name} skip on ${platform} avoids local downloads`, async () => {
      os = platform; context.goToStep.mockClear(); context.completeOnboarding.mockClear(); context.startBackgroundDownloads.mockClear(); goNext.mockClear();
      await act(async () => { renderer = create(React.createElement(component)); });
      await act(async () => { await button(label).props.onClick(); });
      if (platform === 'macos') {
        if (component === SetupOverviewStep) expect(context.goToStep).toHaveBeenCalledWith(4);
        else expect(goNext).toHaveBeenCalled();
        expect(context.completeOnboarding).not.toHaveBeenCalled();
      } else expect(context.completeOnboarding).toHaveBeenCalledWith({ mode: 'cloud' });
      expect(context.startBackgroundDownloads).not.toHaveBeenCalled();
      expect(calls.some(([name]) => name === 'parakeet_download_model' || name === 'builtin_ai_download_model')).toBe(false);
      os = 'macos';
    });
  }
}

import { invoke } from '@tauri-apps/api/core';

export const TRANSCRIPTION_MODEL = 'microsoft/mai-transcribe-2.5';
export const SUMMARY_DEFAULTS: Record<string, string> = {
  openrouter: 'google/gemini-2.5-flash', openai: 'gpt-4o', claude: 'claude-sonnet-4-5-20250929', groq: 'llama-3.3-70b-versatile', ollama: 'llama3.2:latest',
};

export async function saveCloudPlaceholders(preserveExisting = false) {
  const transcript = preserveExisting ? await invoke<{ provider?: string } | null>('api_get_transcript_config').catch(() => null) : null;
  const summary = preserveExisting ? await invoke<{ provider?: string } | null>('api_get_model_config').catch(() => null) : null;
  if (!transcript?.provider || transcript.provider === 'parakeet') await invoke('api_save_transcript_config', { provider: 'openrouter', model: TRANSCRIPTION_MODEL, apiKey: null });
  if (!summary?.provider || summary.provider === 'builtin-ai') await invoke('api_save_model_config', { provider: 'openrouter', model: SUMMARY_DEFAULTS.openrouter, whisperModel: 'large-v3', apiKey: null, ollamaEndpoint: null });
}

export async function isMacOS() {
  try { const { platform } = await import('@tauri-apps/plugin-os'); return platform() === 'macos'; }
  catch { return navigator.userAgent.includes('Mac'); }
}

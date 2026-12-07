import { toast } from 'sonner';
import React, { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { OnboardingContainer } from '../OnboardingContainer';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { isMacOS, saveCloudPlaceholders, SUMMARY_DEFAULTS, TRANSCRIPTION_MODEL } from '@/lib/cloud-onboarding';

export function CloudApiSetupStep() {
  const { ensureDatabaseReady, cancelAndDeleteLocalDownloads, goNext, goPrevious, completeOnboarding } = useOnboarding();
  const [isMac, setIsMac] = useState(false);
  const [key, setKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [transcriptModel, setTranscriptModel] = useState(TRANSCRIPTION_MODEL);
  const [provider, setProvider] = useState('openrouter');
  const [summaryModel, setSummaryModel] = useState(SUMMARY_DEFAULTS.openrouter);
  const [sameKey, setSameKey] = useState(true);
  const [summaryKey, setSummaryKey] = useState('');
  const [endpoint, setEndpoint] = useState('http://localhost:11434');
  const [models, setModels] = useState<string[]>([]);
  const [feedback, setFeedback] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    void isMacOS().then(setIsMac);
    void (async () => {
      if (!await ensureDatabaseReady()) { setError('Database initialization failed'); return; }
      const saved = await invoke<string | null>('api_get_transcript_api_key', { provider: 'openrouter' }).catch(() => null) || await invoke<string | null>('api_get_api_key', { provider: 'openrouter' }).catch(() => null);
      if (saved) setKey(saved);
    })();
    void invoke<{ id: string }[]>('get_openrouter_models').then(result => setModels(result.map(m => m.id))).catch(() => {});
  }, []);
  const finish = async (skip: boolean) => {
    if (!skip && !key.trim()) { setError('Paste your OpenRouter key or click Skip for now.'); return; }
    setBusy(true); setError('');
    try {
      if (!await ensureDatabaseReady()) throw new Error('Database initialization failed');
      const cleanup = await cancelAndDeleteLocalDownloads();
      if (cleanup?.warningMessage) toast.warning(cleanup.warningMessage);
      if (skip) await saveCloudPlaceholders();
      else {
        await invoke('api_save_transcript_config', { provider: 'openrouter', model: transcriptModel.trim(), apiKey: key.trim() });
        await invoke('api_save_model_config', { provider, model: summaryModel.trim(), whisperModel: 'large-v3', apiKey: provider === 'ollama' ? null : (provider === 'openrouter' && sameKey ? key.trim() : summaryKey.trim() || null), ollamaEndpoint: provider === 'ollama' ? endpoint.trim() : null });
      }
      if (await isMacOS()) goNext();
      else { await completeOnboarding({ mode: 'cloud' }); window.location.reload(); }
    } catch (err) { setError(String(err)); } finally { setBusy(false); }
  };
  const inputClass = 'mt-1 w-full rounded-md border border-gray-300 px-3 py-2 text-sm';
  return <OnboardingContainer step={3} totalSteps={isMac ? 4 : 3} title="Connect Cloud APIs" description="Use APIs for transcription and summaries with zero local downloads.">
    <div className="mx-auto max-w-lg space-y-4">
      <div className="space-y-3 rounded-xl border border-gray-200 bg-white p-5"><h3 className="font-medium">Transcription API (OpenRouter)</h3>
        <label className="block text-sm">API Key<input className={inputClass} type={showKey ? 'text' : 'password'} placeholder="sk-or-v1-..." value={key} onChange={e => setKey(e.target.value)} /></label>
        <button type="button" className="text-sm underline" onClick={() => setShowKey(!showKey)}>{showKey ? 'Hide key' : 'Show key'}</button>
        <label className="block text-sm">Model<input className={inputClass} value={transcriptModel} onChange={e => setTranscriptModel(e.target.value)} /></label>
        <button type="button" className="rounded border px-3 py-1 text-sm" onClick={async () => { try { await invoke('openrouter_transcription_test', { apiKey: key, model: transcriptModel }); setFeedback('Connection successful'); } catch (err) { setFeedback(`Test failed: ${String(err)}`); } }}>Test</button>{feedback && <p role="status" className="text-sm">{feedback}</p>}
      </div>
      <div className="space-y-3 rounded-xl border border-gray-200 bg-white p-5"><h3 className="font-medium">Summary API</h3>
        <label className="block text-sm">Provider<select className={inputClass} value={provider} onChange={e => { setProvider(e.target.value); setSummaryModel(SUMMARY_DEFAULTS[e.target.value]); }}><option value="openrouter">OpenRouter</option><option value="openai">OpenAI</option><option value="claude">Anthropic (Claude)</option><option value="groq">Groq</option><option value="ollama">Ollama (Local Server)</option></select></label>
        {provider === 'openrouter' && <label className="block text-sm"><input type="checkbox" checked={sameKey} onChange={e => setSameKey(e.target.checked)} /> Use the same OpenRouter API key</label>}
        {provider === 'ollama' ? <label className="block text-sm">Ollama endpoint<input className={inputClass} value={endpoint} onChange={e => setEndpoint(e.target.value)} /></label> : (provider !== 'openrouter' || !sameKey) && <label className="block text-sm">API Key<input className={inputClass} type="password" value={summaryKey} onChange={e => setSummaryKey(e.target.value)} /></label>}
        <label className="block text-sm">Model<input className={inputClass} list="summary-models" value={summaryModel} onChange={e => setSummaryModel(e.target.value)} /></label><datalist id="summary-models">{[...new Set([SUMMARY_DEFAULTS.openrouter, ...models])].map(model => <option key={model} value={model} />)}</datalist>
      </div>
      {error && <p role="alert" className="text-sm text-red-600">{error}</p>}
      <Button disabled={busy} onClick={() => finish(false)} className="w-full bg-gray-900 text-white">Save &amp; Continue</Button>
      <div className="flex justify-between text-sm"><button type="button" disabled={busy} onClick={goPrevious}>Back</button><button type="button" disabled={busy} onClick={() => finish(true)}>Skip for now — configure in Settings</button></div>
    </div>
  </OnboardingContainer>;
}

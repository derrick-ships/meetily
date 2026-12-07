'use client';

// Fork feature: cloud transcription through OpenRouter (no local model download).
import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { Eye, EyeOff, Loader2 } from 'lucide-react';
import { Input } from './ui/input';
import { Button } from './ui/button';
import { Label } from './ui/label';

export const DEFAULT_OPENROUTER_STT_MODEL = 'microsoft/mai-transcribe-2.5';

interface Props {
  currentModel?: string;
  onSaved: (model: string) => void;
}

export function OpenRouterTranscriptionSettings({ currentModel, onSaved }: Props) {
  const [apiKey, setApiKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [model, setModel] = useState(currentModel || DEFAULT_OPENROUTER_STT_MODEL);
  const [busy, setBusy] = useState<'save' | 'test' | null>(null);

  useEffect(() => {
    // Falls back to the Summary OpenRouter key when no transcription key is saved.
    invoke<string | null>('api_get_transcript_api_key', { provider: 'openrouter' })
      .then((k) => setApiKey(k || ''))
      .catch(() => setApiKey(''));
  }, []);

  useEffect(() => {
    if (currentModel) setModel(currentModel);
  }, [currentModel]);

  const modelName = () => model.trim() || DEFAULT_OPENROUTER_STT_MODEL;

  const handleTest = async () => {
    setBusy('test');
    try {
      await invoke<string>('openrouter_transcription_test', { apiKey, model: modelName() });
      toast.success('OpenRouter transcription works');
    } catch (err) {
      toast.error(`Test failed: ${err}`);
    } finally {
      setBusy(null);
    }
  };

  const handleSave = async () => {
    if (!apiKey.trim()) {
      toast.error('Enter your OpenRouter API key');
      return;
    }
    setBusy('save');
    try {
      await invoke('api_save_transcript_config', {
        provider: 'openrouter',
        model: modelName(),
        apiKey: apiKey.trim(),
      });
      toast.success('Cloud transcription enabled');
      onSaved(modelName());
    } catch (err) {
      toast.error(`Could not save: ${err}`);
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="mt-6 space-y-4 rounded-lg border border-gray-200 bg-white p-4">
      <p className="text-sm text-gray-600">
        Audio is sent to OpenRouter (Microsoft MAI-Transcribe on Azure) while you record, about{' '}
        <span className="font-medium text-gray-900">$0.10 per hour</span>. Nothing is downloaded to this Mac.
      </p>

      <div>
        <Label className="mb-1 block text-sm font-medium text-gray-700">OpenRouter API key</Label>
        <div className="relative">
          <Input
            type={showKey ? 'text' : 'password'}
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            placeholder="sk-or-v1-…"
            autoComplete="off"
            spellCheck={false}
            className="pr-10"
          />
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="absolute inset-y-0 right-0"
            onClick={() => setShowKey((v) => !v)}
            aria-label={showKey ? 'Hide API key' : 'Show API key'}
          >
            {showKey ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
          </Button>
        </div>
        <p className="mt-1 text-xs text-gray-500">Uses your Summary OpenRouter key if this is empty.</p>
      </div>

      <div>
        <Label className="mb-1 block text-sm font-medium text-gray-700">Model</Label>
        <Input
          value={model}
          onChange={(e) => setModel(e.target.value)}
          placeholder={DEFAULT_OPENROUTER_STT_MODEL}
          spellCheck={false}
        />
      </div>

      <div className="flex gap-2">
        <Button type="button" variant="outline" onClick={handleTest} disabled={busy !== null || !apiKey.trim()}>
          {busy === 'test' && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
          Test
        </Button>
        <Button type="button" onClick={handleSave} disabled={busy !== null}>
          {busy === 'save' && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
          Use cloud transcription
        </Button>
      </div>
    </div>
  );
}

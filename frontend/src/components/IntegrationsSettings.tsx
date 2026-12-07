'use client';

import { useState, useEffect, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { Eye, EyeOff, RefreshCw } from 'lucide-react';
import { Switch } from './ui/switch';
import { Button } from './ui/button';
import { Input } from './ui/input';

type PrivacyMode = 'excerpts' | 'full';
type DeliveryStatus = 'pending' | 'delivering' | 'delivered' | 'failed' | 'skipped';

interface WebhookSettings {
  enabled: boolean;
  url: string | null;
  privacyMode: PrivacyMode;
  ownerAliases: string[];
  excludedKeywords: string[];
  timezone: string;
  graceSeconds: number;
}

interface TestResult {
  ok: boolean;
  statusCode: number | null;
  body: string | null;
  error: string | null;
}

interface Delivery {
  id: number;
  eventId: string;
  eventType: string | null;
  meetingId: string | null;
  meetingTitle: string | null;
  status: DeliveryStatus;
  attempts: number | null;
  nextAttemptAt: string | null;
  lastError: string | null;
  lastStatusCode: number | null;
  createdAt: string;
  deliveredAt: string | null;
}

const STATUS_STYLES: Record<DeliveryStatus, string> = {
  pending: 'bg-yellow-100 text-yellow-800',
  delivering: 'bg-blue-100 text-blue-800',
  delivered: 'bg-green-100 text-green-800',
  failed: 'bg-red-100 text-red-800',
  skipped: 'bg-gray-100 text-gray-700',
};

const errMsg = (e: unknown): string =>
  typeof e === 'string' ? e : e instanceof Error ? e.message : JSON.stringify(e);

const parseList = (s: string): string[] =>
  s.split(',').map((x) => x.trim()).filter(Boolean);

const formatTime = (iso: string): string => {
  const d = new Date(iso);
  return isNaN(d.getTime()) ? iso : d.toLocaleString();
};

export function IntegrationsSettings() {
  const [settings, setSettings] = useState<WebhookSettings | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [aliasesText, setAliasesText] = useState('');
  const [keywordsText, setKeywordsText] = useState('');
  const [showUrl, setShowUrl] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<TestResult | null>(null);
  const [testError, setTestError] = useState<string | null>(null);

  const [deliveries, setDeliveries] = useState<Delivery[]>([]);
  const [deliveriesLoading, setDeliveriesLoading] = useState(true);
  const [deliveriesError, setDeliveriesError] = useState<string | null>(null);
  const [actionId, setActionId] = useState<number | null>(null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const s = await invoke<WebhookSettings>('webhook_get_settings');
        if (cancelled) return;
        setSettings(s);
        setAliasesText((s.ownerAliases ?? []).join(', '));
        setKeywordsText((s.excludedKeywords ?? []).join(', '));
      } catch (e) {
        if (!cancelled) setLoadError(errMsg(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const inFlight = useRef(false);
  const fetchDeliveries = useCallback(async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    try {
      const rows = await invoke<Delivery[]>('webhook_list_deliveries', { limit: 20 });
      setDeliveries(Array.isArray(rows) ? rows : []);
      setDeliveriesError(null);
    } catch (e) {
      setDeliveriesError(errMsg(e));
    } finally {
      inFlight.current = false;
      setDeliveriesLoading(false);
    }
  }, []);

  useEffect(() => {
    fetchDeliveries();
    const t = setInterval(fetchDeliveries, 10000);
    return () => clearInterval(t);
  }, [fetchDeliveries]);

  const update = (patch: Partial<WebhookSettings>) =>
    setSettings((prev) => (prev ? { ...prev, ...patch } : prev));

  const buildSettings = (): WebhookSettings | null => {
    if (!settings) return null;
    const grace = Number.isFinite(settings.graceSeconds) ? settings.graceSeconds : 0;
    return {
      ...settings,
      url: settings.url?.trim() ? settings.url.trim() : null,
      ownerAliases: parseList(aliasesText),
      excludedKeywords: parseList(keywordsText),
      graceSeconds: Math.min(3600, Math.max(0, Math.round(grace))),
    };
  };

  const handleSave = async () => {
    const payload = buildSettings();
    if (!payload) return;
    setSaving(true);
    try {
      await invoke('webhook_save_settings', { settings: payload });
      setSettings(payload);
      toast.success('Integration settings saved');
    } catch (e) {
      toast.error('Failed to save settings', { description: errMsg(e) });
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    setTesting(true);
    setTestResult(null);
    setTestError(null);
    try {
      const r = await invoke<TestResult>('webhook_send_test');
      setTestResult(r);
    } catch (e) {
      setTestError(errMsg(e));
    } finally {
      setTesting(false);
    }
  };

  const runAction = async (cmd: 'webhook_retry_delivery' | 'webhook_skip_delivery', id: number) => {
    setActionId(id);
    try {
      await invoke(cmd, { id });
      await fetchDeliveries();
    } catch (e) {
      toast.error('Action failed', { description: errMsg(e) });
    } finally {
      setActionId(null);
    }
  };

  if (loadError) {
    return (
      <div className="mt-6 max-w-3xl rounded-lg border border-red-200 bg-red-50 p-4 text-sm text-red-700">
        Failed to load integration settings: {loadError}
      </div>
    );
  }

  if (!settings) {
    return <div className="mt-6 text-sm text-gray-500">Loading...</div>;
  }

  return (
    <div className="mt-6 max-w-3xl space-y-8">
      <section className="space-y-6 rounded-lg border border-gray-200 bg-white p-6">
        <div>
          <h3 className="text-lg font-semibold text-gray-900">Commitment capture webhook</h3>
          <p className="mt-1 text-sm text-gray-600">
            When a meeting finishes, Meetily sends your commitments to Rerun, which creates Todoist tasks.
          </p>
        </div>

        <div className="flex items-center justify-between">
          <label htmlFor="webhook-enabled" className="text-sm font-medium text-gray-900">
            Enable webhook
          </label>
          <Switch
            id="webhook-enabled"
            checked={settings.enabled}
            onCheckedChange={(v) => update({ enabled: v })}
          />
        </div>

        <div className="space-y-2">
          <label htmlFor="webhook-url" className="text-sm font-medium text-gray-900">
            Webhook URL
          </label>
          <div className="flex gap-2">
            <Input
              id="webhook-url"
              type={showUrl ? 'text' : 'password'}
              autoComplete="off"
              spellCheck={false}
              placeholder="https://app.rerun.build/api/t/…"
              value={settings.url ?? ''}
              onChange={(e) => update({ url: e.target.value })}
            />
            <Button
              type="button"
              variant="outline"
              size="icon"
              onClick={() => setShowUrl((v) => !v)}
              aria-label={showUrl ? 'Hide URL' : 'Show URL'}
            >
              {showUrl ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
            </Button>
          </div>
          <p className="text-xs text-gray-500">This URL is a secret. Treat it like a password.</p>
        </div>

        <fieldset className="space-y-2">
          <legend className="text-sm font-medium text-gray-900">Privacy mode</legend>
          <label className="flex items-start gap-2 text-sm text-gray-700">
            <input
              type="radio"
              name="privacy-mode"
              className="mt-1"
              checked={settings.privacyMode === 'excerpts'}
              onChange={() => update({ privacyMode: 'excerpts' })}
            />
            <span>
              Excerpts only (recommended) — only lines that look like commitments, plus one line of context,
              leave this Mac
            </span>
          </label>
          <label className="flex items-start gap-2 text-sm text-gray-700">
            <input
              type="radio"
              name="privacy-mode"
              className="mt-1"
              checked={settings.privacyMode === 'full'}
              onChange={() => update({ privacyMode: 'full' })}
            />
            <span>Full transcript (capped at ~48 KB)</span>
          </label>
        </fieldset>

        <div className="space-y-2">
          <label htmlFor="webhook-aliases" className="text-sm font-medium text-gray-900">
            Your names / speaker labels
          </label>
          <Input
            id="webhook-aliases"
            placeholder="Derrick, Me, Speaker 1"
            value={aliasesText}
            onChange={(e) => setAliasesText(e.target.value)}
          />
          <p className="text-xs text-gray-500">Used to tell your commitments from other people&apos;s. These names are also sent in the payload, along with the meeting title.</p>
        </div>

        <div className="space-y-2">
          <label htmlFor="webhook-keywords" className="text-sm font-medium text-gray-900">
            Never send meetings whose title contains
          </label>
          <Input
            id="webhook-keywords"
            placeholder="confidential, HR, legal"
            value={keywordsText}
            onChange={(e) => setKeywordsText(e.target.value)}
          />
          <p className="text-xs text-gray-500">Comma-separated, case-insensitive.</p>
        </div>

        <div className="space-y-2">
          <label htmlFor="webhook-grace" className="text-sm font-medium text-gray-900">
            Delay before sending (seconds)
          </label>
          <Input
            id="webhook-grace"
            type="number"
            min={0}
            max={3600}
            className="w-32"
            value={Number.isFinite(settings.graceSeconds) ? settings.graceSeconds : ''}
            onChange={(e) => {
              const n = e.target.value === '' ? NaN : Number(e.target.value);
              update({ graceSeconds: n });
            }}
          />
          <p className="text-xs text-gray-500">
            Time to skip a confidential meeting below before it leaves your Mac.
          </p>
        </div>

        <div className="space-y-3 border-t border-gray-100 pt-4">
          <div className="flex flex-wrap items-center gap-3">
            <Button onClick={handleSave} disabled={saving}>
              {saving ? 'Saving...' : 'Save'}
            </Button>
            <Button variant="outline" onClick={handleTest} disabled={testing}>
              {testing ? 'Sending...' : 'Send test event'}
            </Button>
          </div>
          <p className="text-xs text-gray-500">
            Test events never create Todoist tasks. Save first to test the latest URL.
          </p>
          {testError && (
            <div className="rounded border border-red-200 bg-red-50 p-3 text-sm text-red-700">
              Test failed: {testError}
            </div>
          )}
          {testResult && (
            <div
              className={`rounded border p-3 text-sm ${
                testResult.ok
                  ? 'border-green-200 bg-green-50 text-green-800'
                  : 'border-red-200 bg-red-50 text-red-700'
              }`}
            >
              <div className="font-medium">
                {testResult.ok ? 'Success' : 'Failed'}
                {testResult.statusCode != null && ` (HTTP ${testResult.statusCode})`}
              </div>
              {testResult.error && <div className="mt-1 break-words">{testResult.error}</div>}
              {testResult.body && (
                <pre className="mt-1 whitespace-pre-wrap break-words text-xs">
                  {testResult.body.slice(0, 300)}
                  {testResult.body.length > 300 ? '…' : ''}
                </pre>
              )}
            </div>
          )}
        </div>
      </section>

      <section className="space-y-3 rounded-lg border border-gray-200 bg-white p-6">
        <div className="flex items-center justify-between">
          <h3 className="text-lg font-semibold text-gray-900">Recent deliveries</h3>
          <Button variant="outline" size="sm" onClick={fetchDeliveries}>
            <RefreshCw className="mr-2 h-3.5 w-3.5" />
            Refresh
          </Button>
        </div>
        {deliveriesError && (
          <div className="rounded border border-red-200 bg-red-50 p-3 text-sm text-red-700">
            Failed to load deliveries: {deliveriesError}
          </div>
        )}
        {deliveriesLoading ? (
          <p className="text-sm text-gray-500">Loading...</p>
        ) : deliveries.length === 0 ? (
          <p className="text-sm text-gray-500">No deliveries yet.</p>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead className="text-xs uppercase text-gray-500">
                <tr>
                  <th className="py-2 pr-3">Meeting</th>
                  <th className="py-2 pr-3">Status</th>
                  <th className="py-2 pr-3">Attempts</th>
                  <th className="py-2 pr-3">Created</th>
                  <th className="py-2 pr-3">Last error</th>
                  <th className="py-2" />
                </tr>
              </thead>
              <tbody>
                {deliveries.map((d) => (
                  <tr key={d.id} className="border-t border-gray-100 align-top">
                    <td className="py-2 pr-3">{d.meetingTitle || d.meetingId || d.eventType}</td>
                    <td className="py-2 pr-3">
                      <span
                        className={`rounded-full px-2 py-0.5 text-xs font-medium ${STATUS_STYLES[d.status] ?? STATUS_STYLES.skipped}`}
                      >
                        {d.status}
                      </span>
                    </td>
                    <td className="py-2 pr-3">{d.attempts ?? 0}</td>
                    <td className="whitespace-nowrap py-2 pr-3">{formatTime(d.createdAt)}</td>
                    <td className="max-w-[16rem] break-words py-2 pr-3 text-xs text-red-600">
                      {d.lastError ?? (d.lastStatusCode ? `HTTP ${d.lastStatusCode}` : '')}
                    </td>
                    <td className="py-2 text-right">
                      {d.status === 'pending' && (
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={actionId === d.id}
                          onClick={() => runAction('webhook_skip_delivery', d.id)}
                        >
                          Skip
                        </Button>
                      )}
                      {d.status === 'failed' && d.lastError !== 'excluded_by_keyword' && (
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={actionId === d.id}
                          onClick={() => runAction('webhook_retry_delivery', d.id)}
                        >
                          Retry
                        </Button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}

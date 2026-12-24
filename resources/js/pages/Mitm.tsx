import { type FormEvent, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface CaInfo {
    exists: boolean;
    subject?: string;
    expiresAt?: string;
    fingerprint?: string;
    certPath?: string;
    keyPath?: string;
    error?: string;
}

interface MitmStatus {
    enabled: boolean;
    port: number;
    running: boolean;
    proxyUrl: string;
    ca: CaInfo;
}

export default function Mitm({ status }: { status: MitmStatus }) {
    const [enabled, setEnabled] = useState(status.enabled);
    const [port, setPort] = useState(status.port);
    const [host, setHost] = useState('');
    const [message, setMessage] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [busy, setBusy] = useState(false);

    async function call(url: string, method: string, body?: unknown): Promise<boolean> {
        setBusy(true);
        setError(null);
        setMessage(null);
        try {
            const response = await fetch(url, {
                method,
                headers: body === undefined ? undefined : { 'content-type': 'application/json' },
                body: body === undefined ? undefined : JSON.stringify(body),
            });
            if (!response.ok) {
                const payload = await response.json().catch(() => null);
                setError(payload?.error ?? `Request failed with status ${response.status}`);
                return false;
            }
            return true;
        } catch (err) {
            setError(err instanceof Error ? err.message : 'Request failed');
            return false;
        } finally {
            setBusy(false);
        }
    }

    async function saveSettings(event: FormEvent) {
        event.preventDefault();
        if (await call('/api/mitm', 'POST', { enabled, port })) {
            setMessage('Settings saved');
        }
    }

    async function generateCa() {
        if (await call('/api/mitm/cert/generate', 'POST')) {
            setMessage('Root CA generated');
        }
    }

    async function deleteCa() {
        if (await call('/api/mitm/cert', 'DELETE')) {
            setMessage('Root CA and host certificates removed');
        }
    }

    async function generateHost(event: FormEvent) {
        event.preventDefault();
        if (await call('/api/mitm/cert/host', 'POST', { host })) {
            setMessage(`Certificate generated for ${host}`);
        }
    }

    return (
        <AppLayout title="MITM">
            {message && <p className="mb-4 text-sm text-emerald-600">{message}</p>}
            {error && <p className="mb-4 text-sm text-red-600">{error}</p>}

            <div className="mb-8 grid gap-4 md:grid-cols-2">
                <div className="rounded-lg border border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900">
                    <h2 className="mb-3 text-sm font-medium">Proxy settings</h2>
                    <form onSubmit={saveSettings} className="space-y-3">
                        <label className="flex items-center gap-2 text-sm">
                            <input
                                type="checkbox"
                                checked={enabled}
                                onChange={(event) => setEnabled(event.target.checked)}
                            />
                            Enable MITM proxy
                        </label>
                        <label className="block text-sm">
                            <span className="text-text-muted">Port</span>
                            <input
                                type="number"
                                min={1}
                                max={65535}
                                value={port}
                                onChange={(event) => setPort(Number(event.target.value))}
                                className="mt-1 w-full rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                            />
                        </label>
                        <button
                            type="submit"
                            disabled={busy}
                            className="rounded bg-zinc-900 px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50 dark:bg-zinc-100 dark:text-zinc-900"
                        >
                            Save
                        </button>
                    </form>
                    <dl className="mt-4 space-y-1 text-xs">
                        <div className="flex justify-between">
                            <dt className="text-text-muted">Running</dt>
                            <dd>{status.running ? 'yes' : 'no'}</dd>
                        </div>
                        <div className="flex justify-between">
                            <dt className="text-text-muted">Proxy URL</dt>
                            <dd>
                                <code>{status.proxyUrl}</code>
                            </dd>
                        </div>
                    </dl>
                </div>

                <div className="rounded-lg border border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900">
                    <h2 className="mb-3 text-sm font-medium">Root CA</h2>
                    {status.ca.exists ? (
                        <dl className="space-y-1 text-xs">
                            <div className="flex justify-between gap-2">
                                <dt className="text-text-muted">Subject</dt>
                                <dd className="text-right">{status.ca.subject ?? '—'}</dd>
                            </div>
                            <div className="flex justify-between gap-2">
                                <dt className="text-text-muted">Expires</dt>
                                <dd>{status.ca.expiresAt ?? '—'}</dd>
                            </div>
                            <div className="flex justify-between gap-2">
                                <dt className="text-text-muted">Fingerprint</dt>
                                <dd className="break-all text-right font-mono">{status.ca.fingerprint ?? '—'}</dd>
                            </div>
                        </dl>
                    ) : (
                        <p className="text-sm text-text-muted">No root CA generated yet.</p>
                    )}
                    <div className="mt-4 flex flex-wrap gap-2">
                        <button
                            onClick={() => void generateCa()}
                            disabled={busy}
                            className="rounded border border-zinc-300 px-3 py-1.5 text-sm disabled:opacity-50 dark:border-zinc-700"
                        >
                            Generate CA
                        </button>
                        {status.ca.exists && (
                            <>
                                <a
                                    href="/api/mitm/cert"
                                    className="rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700"
                                >
                                    Download PEM
                                </a>
                                <button
                                    onClick={() => void deleteCa()}
                                    disabled={busy}
                                    className="rounded border border-red-300 px-3 py-1.5 text-sm text-red-600 disabled:opacity-50 dark:border-red-900"
                                >
                                    Delete CA
                                </button>
                            </>
                        )}
                    </div>
                </div>
            </div>

            <div className="rounded-lg border border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900">
                <h2 className="mb-3 text-sm font-medium">Host certificate</h2>
                <form onSubmit={generateHost} className="flex flex-wrap gap-2">
                    <input
                        value={host}
                        onChange={(event) => setHost(event.target.value)}
                        placeholder="api.anthropic.com"
                        className="flex-1 rounded border border-zinc-300 px-3 py-1.5 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                    />
                    <button
                        type="submit"
                        disabled={busy || !host.trim()}
                        className="rounded bg-zinc-900 px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50 dark:bg-zinc-100 dark:text-zinc-900"
                    >
                        Generate certificate
                    </button>
                </form>
                <p className="mt-2 text-xs text-text-muted">
                    Certificates are signed by the root CA and written under <code>storage/app/mitm/certs</code>.
                </p>
            </div>
        </AppLayout>
    );
}

import { useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface TrayStatus {
    platform: string;
    autostartPath: string;
    installed: boolean;
    enabled: boolean;
}

export default function Tray({ status: initial }: { status: TrayStatus }) {
    const [status, setStatus] = useState(initial);
    const [message, setMessage] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [busy, setBusy] = useState(false);

    async function run(action: 'install' | 'uninstall') {
        setBusy(true);
        setError(null);
        setMessage(null);
        try {
            const response = await fetch(`/api/config/tray/${action}`, { method: 'POST' });
            const payload = await response.json();
            if (payload.status) setStatus(payload.status);
            if (payload.ok) {
                setMessage(
                    action === 'install'
                        ? 'Autostart entry installed'
                        : payload.removed
                          ? 'Autostart entry removed'
                          : 'No autostart entry to remove',
                );
            } else {
                setError(payload.error ?? 'Action failed');
            }
        } catch (err) {
            setError(err instanceof Error ? err.message : 'Action failed');
        } finally {
            setBusy(false);
        }
    }

    return (
        <AppLayout title="Tray">
            {message && <p className="mb-4 text-sm text-emerald-600">{message}</p>}
            {error && <p className="mb-4 text-sm text-red-600">{error}</p>}

            <div className="max-w-2xl rounded-[14px] border border-border bg-surface p-4    ">
                <h2 className="mb-3 text-sm font-medium">Desktop tray / autostart</h2>
                <dl className="space-y-2 text-sm">
                    <div className="flex justify-between gap-4">
                        <dt className="text-text-muted">Platform</dt>
                        <dd>{status.platform}</dd>
                    </div>
                    <div className="flex justify-between gap-4">
                        <dt className="text-text-muted">Tray mode enabled this session</dt>
                        <dd>{status.enabled ? 'yes' : 'no'}</dd>
                    </div>
                    <div className="flex justify-between gap-4">
                        <dt className="text-text-muted">Autostart installed</dt>
                        <dd>{status.installed ? 'yes' : 'no'}</dd>
                    </div>
                    <div className="flex justify-between gap-4">
                        <dt className="text-text-muted">Autostart path</dt>
                        <dd className="break-all font-mono text-xs">{status.autostartPath || '—'}</dd>
                    </div>
                </dl>
                <div className="mt-4 flex gap-2">
                    <button
                        onClick={() => void run('install')}
                        disabled={busy || status.installed}
                        className="rounded bg-primary px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50    "
                    >
                        Install autostart
                    </button>
                    <button
                        onClick={() => void run('uninstall')}
                        disabled={busy || !status.installed}
                        className="rounded border border-border px-3 py-1.5 text-sm disabled:opacity-50  "
                    >
                        Remove autostart
                    </button>
                </div>
                <p className="mt-3 text-xs text-text-muted">
                    Start the server in tray mode with <code>9router --tray</code> (sets <code>TRAY_ENABLED=1</code>).
                </p>
            </div>
        </AppLayout>
    );
}

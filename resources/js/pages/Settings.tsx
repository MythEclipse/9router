import { type FormEvent, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

export default function Settings({ settings }: { settings: Record<string, unknown> }) {
    const [json, setJson] = useState(JSON.stringify(settings, null, 2));
    const [message, setMessage] = useState('');

    async function save(event: FormEvent) {
        event.preventDefault();
        setMessage('');
        try {
            const parsed = JSON.parse(json);
            const response = await fetch('/api/settings', {
                method: 'PATCH',
                headers: { 'content-type': 'application/json' },
                body: JSON.stringify(parsed),
            });
            setMessage(response.ok ? 'Saved.' : 'Failed to save settings.');
        } catch {
            setMessage('Invalid JSON.');
        }
    }

    async function downloadBackup() {
        const response = await fetch('/api/backup');
        const blob = await response.blob();
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = '9router-backup.json';
        anchor.click();
        URL.revokeObjectURL(url);
    }

    return (
        <AppLayout title="Settings">
            <form onSubmit={save} className="mb-6">
                <textarea
                    value={json}
                    onChange={(event) => setJson(event.target.value)}
                    rows={16}
                    spellCheck={false}
                    className="w-full rounded-lg border border-zinc-300 bg-white p-4 font-mono text-sm dark:border-zinc-700 dark:bg-zinc-900"
                />
                <div className="mt-3 flex items-center gap-3">
                    <button
                        type="submit"
                        className="rounded bg-zinc-900 px-4 py-2 text-sm font-medium text-white dark:bg-zinc-100 dark:text-zinc-900"
                    >
                        Save settings
                    </button>
                    <button
                        type="button"
                        onClick={downloadBackup}
                        className="rounded border border-zinc-300 px-4 py-2 text-sm dark:border-zinc-700"
                    >
                        Download backup
                    </button>
                    {message && <span className="text-sm text-text-muted">{message}</span>}
                </div>
            </form>
        </AppLayout>
    );
}

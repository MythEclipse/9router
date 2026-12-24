import { type FormEvent, useState } from 'react';
import Icon from '../components/Icon';
import { Button, Card, inputClass } from '../components/ui';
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
            <Card className="p-5">
                <form onSubmit={save}>
                    <label className="mb-2 block text-xs font-semibold uppercase tracking-wider text-text-muted">
                        Configuration JSON
                    </label>
                    <textarea
                        value={json}
                        onChange={(event) => setJson(event.target.value)}
                        rows={18}
                        spellCheck={false}
                        className={`${inputClass} w-full font-mono text-xs leading-relaxed`}
                    />
                    <div className="mt-4 flex flex-wrap items-center gap-3">
                        <Button type="submit">
                            <Icon name="save" className="size-4 text-[18px]" />
                            Save settings
                        </Button>
                        <Button type="button" variant="secondary" onClick={downloadBackup}>
                            <Icon name="download" className="size-4 text-[18px]" />
                            Download backup
                        </Button>
                        {message && <span className="text-sm text-text-muted">{message}</span>}
                    </div>
                </form>
            </Card>
        </AppLayout>
    );
}

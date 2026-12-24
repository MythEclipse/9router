import { type FormEvent, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface ApiKey {
    id: string;
    key: string;
    name?: string | null;
    isActive: boolean;
    usedTokens: number;
    tokenLimit: number;
}

export default function Keys({ keys }: { keys: ApiKey[] }) {
    const [name, setName] = useState('');

    async function create(event: FormEvent) {
        event.preventDefault();
        const response = await fetch('/api/keys', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ name }),
        });
        if (response.ok) {
            window.location.reload();
        }
    }

    async function remove(id: string) {
        await fetch(`/api/keys/${id}`, { method: 'DELETE' });
        window.location.reload();
    }

    return (
        <AppLayout title="API Keys">
            <form
                onSubmit={create}
                className="mb-8 flex gap-3 rounded-lg border border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900"
            >
                <input
                    placeholder="Key name"
                    value={name}
                    onChange={(event) => setName(event.target.value)}
                    className="flex-1 rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <button
                    type="submit"
                    className="rounded bg-zinc-900 px-3 py-2 text-sm font-medium text-white dark:bg-zinc-100 dark:text-zinc-900"
                >
                    Create key
                </button>
            </form>

            <div className="space-y-2">
                {keys.map((key) => (
                    <div
                        key={key.id}
                        className="flex items-center justify-between rounded-lg border border-zinc-200 bg-white px-4 py-3 text-sm dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        <div>
                            <div className="font-medium">{key.name || '(unnamed)'}</div>
                            <code className="text-xs text-text-muted">{key.key}</code>
                        </div>
                        <div className="flex items-center gap-4">
                            <span className="text-text-muted">
                                {key.usedTokens} / {key.tokenLimit || '∞'} tokens
                            </span>
                            <button onClick={() => remove(key.id)} className="text-red-600 hover:underline">
                                Delete
                            </button>
                        </div>
                    </div>
                ))}
                {keys.length === 0 && <p className="text-sm text-text-muted">No API keys yet.</p>}
            </div>
        </AppLayout>
    );
}

import { type FormEvent, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface Combo {
    id: string;
    name: string;
    models: string[];
}

export default function Combos({ combos }: { combos: Combo[] }) {
    const [name, setName] = useState('');
    const [models, setModels] = useState('');

    async function create(event: FormEvent) {
        event.preventDefault();
        const list = models
            .split(',')
            .map((entry) => entry.trim())
            .filter(Boolean);
        const response = await fetch('/api/combos', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ name, models: list }),
        });
        if (response.ok) {
            window.location.reload();
        }
    }

    async function remove(id: string) {
        await fetch(`/api/combos/${id}`, { method: 'DELETE' });
        window.location.reload();
    }

    return (
        <AppLayout title="Combos">
            <form
                onSubmit={create}
                className="mb-8 grid gap-3 rounded-lg border border-zinc-200 bg-white p-4 md:grid-cols-3 dark:border-zinc-800 dark:bg-zinc-900"
            >
                <input
                    placeholder="Combo name"
                    value={name}
                    onChange={(event) => setName(event.target.value)}
                    required
                    className="rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <input
                    placeholder="openai/gpt-4o-mini, claude/claude-sonnet-4"
                    value={models}
                    onChange={(event) => setModels(event.target.value)}
                    className="rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                />
                <button
                    type="submit"
                    className="rounded bg-zinc-900 px-3 py-2 text-sm font-medium text-white dark:bg-zinc-100 dark:text-zinc-900"
                >
                    Create combo
                </button>
            </form>

            <div className="space-y-2">
                {combos.map((combo) => (
                    <div
                        key={combo.id}
                        className="flex items-center justify-between rounded-lg border border-zinc-200 bg-white px-4 py-3 text-sm dark:border-zinc-800 dark:bg-zinc-900"
                    >
                        <div>
                            <span className="font-medium">{combo.name}</span>
                            <span className="ml-2 text-text-muted">{combo.models.join(', ')}</span>
                        </div>
                        <button onClick={() => remove(combo.id)} className="text-red-600 hover:underline">
                            Delete
                        </button>
                    </div>
                ))}
                {combos.length === 0 && <p className="text-sm text-text-muted">No combos yet.</p>}
            </div>
        </AppLayout>
    );
}

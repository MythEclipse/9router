import { type FormEvent, useState } from 'react';
import Icon from '../components/Icon';
import { Badge, Button, Card, inputClass } from '../components/ui';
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

    async function duplicate(id: string) {
        const response = await fetch(`/api/combos/${id}/duplicate`, { method: 'POST' });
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
            <Card className="mb-6 p-4">
                <form onSubmit={create} className="grid gap-3 md:grid-cols-3">
                    <input
                        placeholder="Combo name"
                        value={name}
                        onChange={(event) => setName(event.target.value)}
                        required
                        className={inputClass}
                    />
                    <input
                        placeholder="openai/gpt-4o-mini, claude/claude-sonnet-4"
                        value={models}
                        onChange={(event) => setModels(event.target.value)}
                        className={inputClass}
                    />
                    <Button type="submit">
                        <Icon name="add" className="size-4 text-[18px]" />
                        Create combo
                    </Button>
                </form>
            </Card>

            <div className="space-y-2.5">
                {combos.map((combo) => (
                    <Card
                        key={combo.id}
                        className="flex flex-col gap-3 px-4 py-3.5 transition hover:border-primary/40 sm:flex-row sm:items-center sm:justify-between"
                    >
                        <div className="min-w-0">
                            <div className="flex items-center gap-2 font-medium text-text-main">
                                <Icon name="layers" className="size-4 text-[18px] text-primary" />
                                <span>{combo.name}</span>
                            </div>
                            <div className="mt-2 flex flex-wrap gap-1.5">
                                {combo.models.map((model, idx) => (
                                    <Badge key={`${model}-${idx}`} tone={idx === 0 ? 'primary' : 'default'}>
                                        <span className="font-mono">{model}</span>
                                    </Badge>
                                ))}
                            </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-2">
                            <Button variant="secondary" onClick={() => duplicate(combo.id)}>
                                Duplicate
                            </Button>
                            <Button variant="danger" onClick={() => remove(combo.id)}>
                                Delete
                            </Button>
                        </div>
                    </Card>
                ))}
                {combos.length === 0 && (
                    <Card className="px-4 py-8 text-center text-sm text-text-muted">No combos yet.</Card>
                )}
            </div>
        </AppLayout>
    );
}

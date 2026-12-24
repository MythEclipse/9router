import { type FormEvent, useState } from 'react';
import Icon from '../components/Icon';
import { Badge, Button, Card, inputClass } from '../components/ui';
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
    const [copiedId, setCopiedId] = useState<string | null>(null);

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

    function copyKey(key: ApiKey) {
        navigator.clipboard?.writeText(key.key).catch(() => {});
        setCopiedId(key.id);
        setTimeout(() => setCopiedId(null), 1500);
    }

    return (
        <AppLayout title="API Keys">
            <Card className="mb-6 p-4">
                <form onSubmit={create} className="flex flex-col gap-3 sm:flex-row">
                    <input
                        placeholder="Key name"
                        value={name}
                        onChange={(event) => setName(event.target.value)}
                        className={`${inputClass} flex-1`}
                    />
                    <Button type="submit">
                        <Icon name="add" className="size-4 text-[18px]" />
                        Create key
                    </Button>
                </form>
            </Card>

            <div className="space-y-2.5">
                {keys.map((key) => (
                    <Card
                        key={key.id}
                        className="flex flex-col gap-3 px-4 py-3.5 transition hover:border-primary/40 sm:flex-row sm:items-center sm:justify-between"
                    >
                        <div className="min-w-0">
                            <div className="flex items-center gap-2">
                                <span className="font-medium text-text-main">{key.name || '(unnamed)'}</span>
                                <Badge tone={key.isActive ? 'success' : 'danger'}>
                                    {key.isActive ? 'active' : 'disabled'}
                                </Badge>
                            </div>
                            <code className="mt-1 block truncate font-mono text-xs text-text-muted">{key.key}</code>
                        </div>
                        <div className="flex shrink-0 items-center gap-2">
                            <span className="mr-2 text-xs tabular-nums text-text-muted">
                                {key.usedTokens.toLocaleString()} /{' '}
                                {key.tokenLimit ? key.tokenLimit.toLocaleString() : '∞'} tokens
                            </span>
                            <Button variant="secondary" onClick={() => copyKey(key)}>
                                {copiedId === key.id ? 'Copied' : 'Copy'}
                            </Button>
                            <Button variant="danger" onClick={() => remove(key.id)}>
                                Delete
                            </Button>
                        </div>
                    </Card>
                ))}
                {keys.length === 0 && (
                    <Card className="px-4 py-8 text-center text-sm text-text-muted">No API keys yet.</Card>
                )}
            </div>
        </AppLayout>
    );
}

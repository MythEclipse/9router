import { type FormEvent, useMemo, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface ProviderOAuth {
    provider: string;
    alias: string;
    name: string;
    configured: boolean;
    clientIdEnv: string;
    clientSecretEnv: string;
    authorizeUrlEnv: string;
    tokenUrlEnv: string;
}

export default function OAuth({ providers }: { providers: ProviderOAuth[] }) {
    const [query, setQuery] = useState('');
    const [onlyConfigured, setOnlyConfigured] = useState(false);
    const [selected, setSelected] = useState<ProviderOAuth | null>(null);
    const [accessToken, setAccessToken] = useState('');
    const [name, setName] = useState('');
    const [message, setMessage] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [busy, setBusy] = useState(false);

    const filtered = useMemo(() => {
        const needle = query.trim().toLowerCase();
        return providers.filter((item) => {
            if (onlyConfigured && !item.configured) return false;
            if (!needle) return true;
            return [item.provider, item.alias, item.name].some((value) => value.toLowerCase().includes(needle));
        });
    }, [providers, query, onlyConfigured]);

    const configuredCount = useMemo(() => providers.filter((item) => item.configured).length, [providers]);

    function openImport(provider: ProviderOAuth) {
        setSelected(provider);
        setAccessToken('');
        setName(`${provider.name} (import)`);
        setMessage(null);
        setError(null);
    }

    async function importToken(event: FormEvent) {
        event.preventDefault();
        if (!selected) return;
        setBusy(true);
        setError(null);
        setMessage(null);
        try {
            const response = await fetch(`/api/oauth/${encodeURIComponent(selected.provider)}/import`, {
                method: 'POST',
                headers: { 'content-type': 'application/json' },
                body: JSON.stringify({ accessToken, name }),
            });
            if (!response.ok) {
                const payload = await response.json().catch(() => null);
                setError(payload?.error ?? `Import failed with status ${response.status}`);
                return;
            }
            setMessage(`Imported token for ${selected.name}`);
            setSelected(null);
        } catch (err) {
            setError(err instanceof Error ? err.message : 'Import failed');
        } finally {
            setBusy(false);
        }
    }

    return (
        <AppLayout title="OAuth">
            {message && <p className="mb-4 text-sm text-emerald-600">{message}</p>}
            {error && <p className="mb-4 text-sm text-red-600">{error}</p>}

            <div className="mb-4 flex flex-wrap items-center gap-2">
                <input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder="Filter providers…"
                    className="flex-1 rounded border border-border px-3 py-1.5 text-sm    "
                />
                <label className="flex items-center gap-1.5 text-sm">
                    <input
                        type="checkbox"
                        checked={onlyConfigured}
                        onChange={(event) => setOnlyConfigured(event.target.checked)}
                    />
                    Configured only ({configuredCount})
                </label>
                <span className="text-xs text-text-muted">
                    {filtered.length} of {providers.length}
                </span>
            </div>

            <div className="overflow-hidden rounded-[14px] border border-border bg-surface    ">
                <table className="w-full text-left text-sm">
                    <thead className="border-b border-border bg-bg-alt    ">
                        <tr>
                            <th className="px-4 py-2">Provider</th>
                            <th className="px-4 py-2">Alias</th>
                            <th className="px-4 py-2">Configured</th>
                            <th className="px-4 py-2">Client ID env</th>
                            <th className="px-4 py-2" />
                        </tr>
                    </thead>
                    <tbody>
                        {filtered.map((item) => (
                            <tr key={item.provider} className="border-b border-border-subtle last:border-0  ">
                                <td className="px-4 py-2 font-medium">{item.name}</td>
                                <td className="px-4 py-2 text-text-muted">{item.alias}</td>
                                <td className="px-4 py-2">
                                    <span className={item.configured ? 'text-emerald-600' : 'text-text-muted'}>
                                        {item.configured ? 'yes' : 'no'}
                                    </span>
                                </td>
                                <td className="px-4 py-2 font-mono text-xs">{item.clientIdEnv}</td>
                                <td className="px-4 py-2 text-right">
                                    <button
                                        onClick={() => openImport(item)}
                                        className="rounded border border-border px-2 py-1 text-xs  "
                                    >
                                        Import token
                                    </button>
                                </td>
                            </tr>
                        ))}
                    </tbody>
                </table>
                {filtered.length === 0 && (
                    <p className="p-6 text-center text-sm text-text-muted">No matching providers.</p>
                )}
            </div>

            {selected && (
                <div className="mt-4 rounded-[14px] border border-border bg-surface p-4    ">
                    <div className="mb-3 flex items-center justify-between">
                        <h2 className="text-sm font-medium">Import token — {selected.name}</h2>
                        <button onClick={() => setSelected(null)} className="text-xs text-text-muted hover:underline">
                            Close
                        </button>
                    </div>
                    <p className="mb-3 text-xs text-text-muted">
                        OAuth app settings read <code>{selected.clientIdEnv}</code>,{' '}
                        <code>{selected.clientSecretEnv}</code>, <code>{selected.authorizeUrlEnv}</code> and{' '}
                        <code>{selected.tokenUrlEnv}</code>.
                    </p>
                    <form onSubmit={importToken} className="space-y-3">
                        <label className="block text-sm">
                            <span className="text-text-muted">Access token</span>
                            <input
                                value={accessToken}
                                onChange={(event) => setAccessToken(event.target.value)}
                                required
                                className="mt-1 w-full rounded border border-border px-3 py-1.5 font-mono text-xs    "
                            />
                        </label>
                        <label className="block text-sm">
                            <span className="text-text-muted">Connection name</span>
                            <input
                                value={name}
                                onChange={(event) => setName(event.target.value)}
                                className="mt-1 w-full rounded border border-border px-3 py-1.5 text-sm    "
                            />
                        </label>
                        <button
                            type="submit"
                            disabled={busy || !accessToken.trim()}
                            className="rounded bg-primary px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50    "
                        >
                            Import
                        </button>
                    </form>
                </div>
            )}
        </AppLayout>
    );
}

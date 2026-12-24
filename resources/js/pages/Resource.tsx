import { useEffect, useState } from 'react';
import AppLayout from '../layouts/AppLayout';

interface ResourceProps {
    title: string;
    endpoint: string;
}

export default function Resource({ title, endpoint }: ResourceProps) {
    const [data, setData] = useState<unknown>(null);
    const [error, setError] = useState<string | null>(null);
    const [loading, setLoading] = useState(true);

    async function load() {
        setLoading(true);
        setError(null);
        try {
            const response = await fetch(endpoint);
            if (!response.ok) {
                setError(`Request failed with status ${response.status}`);
                setData(null);
                return;
            }
            const contentType = response.headers.get('content-type') || '';
            setData(contentType.includes('json') ? await response.json() : await response.text());
        } catch (err) {
            setError(err instanceof Error ? err.message : 'Request failed');
        } finally {
            setLoading(false);
        }
    }

    useEffect(() => {
        void load();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [endpoint]);

    return (
        <AppLayout title={title}>
            <div className="mb-4 flex items-center justify-between">
                <code className="text-xs text-zinc-500">{endpoint}</code>
                <button
                    onClick={() => void load()}
                    className="rounded border border-zinc-300 px-3 py-1 text-xs hover:bg-zinc-100 dark:border-zinc-700 dark:hover:bg-zinc-800"
                >
                    Refresh
                </button>
            </div>
            {loading && <p className="text-sm text-zinc-500">Loading…</p>}
            {error && <p className="text-sm text-red-600">{error}</p>}
            {!loading && !error && (
                <pre className="max-h-[70vh] overflow-auto rounded-lg border border-zinc-200 bg-white p-4 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                    {typeof data === 'string' ? data : JSON.stringify(data, null, 2)}
                </pre>
            )}
        </AppLayout>
    );
}

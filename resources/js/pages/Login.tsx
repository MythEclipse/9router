import { Head } from '@inertiajs/react';
import { type FormEvent, useState } from 'react';

export default function Login({ appName }: { appName: string }) {
    const [password, setPassword] = useState('');
    const [error, setError] = useState('');
    const [busy, setBusy] = useState(false);

    async function submit(event: FormEvent) {
        event.preventDefault();
        setBusy(true);
        setError('');
        const response = await fetch('/api/auth/login', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ password }),
        });
        if (response.ok) {
            window.location.href = '/';
            return;
        }
        const body = await response.json().catch(() => ({}));
        setError(body.error ?? 'Login failed');
        setBusy(false);
    }

    return (
        <>
            <Head title={`Login · ${appName}`} />
            <div className="flex min-h-screen items-center justify-center bg-zinc-50 dark:bg-zinc-950">
                <form
                    onSubmit={submit}
                    className="w-full max-w-sm rounded-lg border border-zinc-200 bg-white p-8 shadow-sm dark:border-zinc-800 dark:bg-zinc-900"
                >
                    <h1 className="mb-6 text-xl font-semibold text-zinc-900 dark:text-zinc-100">{appName}</h1>
                    <label className="mb-2 block text-sm text-zinc-600 dark:text-zinc-400" htmlFor="password">
                        Password
                    </label>
                    <input
                        id="password"
                        type="password"
                        value={password}
                        onChange={(event) => setPassword(event.target.value)}
                        autoFocus
                        className="mb-4 w-full rounded border border-zinc-300 px-3 py-2 text-sm dark:border-zinc-700 dark:bg-zinc-800"
                    />
                    {error && <p className="mb-4 text-sm text-red-600">{error}</p>}
                    <button
                        type="submit"
                        disabled={busy}
                        className="w-full rounded bg-zinc-900 px-3 py-2 text-sm font-medium text-white disabled:opacity-50 dark:bg-zinc-100 dark:text-zinc-900"
                    >
                        {busy ? 'Signing in…' : 'Sign in'}
                    </button>
                </form>
            </div>
        </>
    );
}

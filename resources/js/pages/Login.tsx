import { Head } from '@inertiajs/react';
import { type FormEvent, useState } from 'react';

export default function Login() {
    const [password, setPassword] = useState('');
    const [error, setError] = useState('');
    const [loading, setLoading] = useState(false);

    async function submit(event: FormEvent) {
        event.preventDefault();
        setError('');
        setLoading(true);
        try {
            const response = await fetch('/api/auth/login', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ password }),
            });
            const data = await response.json();
            if (!response.ok) {
                setError(data.error ?? 'Invalid password');
                return;
            }
            window.location.href = '/';
        } finally {
            setLoading(false);
        }
    }

    return (
        <>
            <Head title="Sign in · 9Router" />
            <div className="flex min-h-screen items-center justify-center bg-bg p-4 text-text-main">
                <form
                    onSubmit={submit}
                    className="w-full max-w-sm rounded-[14px] border border-border bg-surface p-8 shadow-[0_12px_28px_-4px_rgba(60,50,45,0.08)]"
                >
                    <div className="mb-6 flex items-center gap-3">
                        <span className="flex h-10 w-10 items-center justify-center rounded-[12px] bg-primary text-base font-bold text-white shadow-[0_2px_12px_-2px_rgba(229,106,74,0.45)]">
                            9R
                        </span>
                        <div>
                            <h1 className="text-xl font-semibold tracking-tight text-text-main">9Router</h1>
                            <p className="text-xs text-text-muted">AI Routing Gateway</p>
                        </div>
                    </div>

                    <label className="mb-1.5 block text-xs font-medium text-text-muted">Dashboard Password</label>
                    <input
                        type="password"
                        value={password}
                        onChange={(e) => setPassword(e.target.value)}
                        placeholder="Enter password"
                        autoFocus
                        className="mb-4 w-full rounded-[10px] border border-border bg-bg px-3.5 py-2.5 text-sm text-text-main outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20"
                    />

                    {error && (
                        <p className="mb-4 rounded-[10px] border border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger">
                            {error}
                        </p>
                    )}

                    <button
                        type="submit"
                        disabled={loading}
                        className="w-full rounded-[10px] bg-primary px-4 py-2.5 text-sm font-medium text-white shadow-[0_2px_12px_-2px_rgba(229,106,74,0.35)] transition hover:bg-primary-hover disabled:opacity-60"
                    >
                        {loading ? 'Signing in…' : 'Sign in'}
                    </button>
                </form>
            </div>
        </>
    );
}

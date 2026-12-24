import { Head, Link } from '@inertiajs/react';

interface Props {
    error: {
        status: number;
        message: string;
    };
}

export default function Error({ error }: Props) {
    return (
        <>
            <Head title={`${error.status} · 9Router`} />
            <div className="flex min-h-screen items-center justify-center bg-bg px-6 text-text-main">
                <main className="w-full max-w-lg rounded-[14px] border border-border bg-surface p-8 shadow-[var(--shadow-elev)]">
                    <div className="mb-6 flex items-center gap-3">
                        <span className="flex h-10 w-10 items-center justify-center rounded-[12px] bg-primary text-base font-bold text-white">
                            9R
                        </span>
                        <div>
                            <h1 className="text-lg font-semibold tracking-tight">9Router</h1>
                            <p className="text-xs text-text-muted">AI Routing Gateway</p>
                        </div>
                    </div>
                    <p className="text-sm font-medium text-text-main">
                        {error.status} <span className="mx-1 text-text-subtle">·</span> {error.message}
                    </p>
                    <Link
                        href="/dashboard"
                        className="mt-6 inline-flex rounded-[10px] bg-primary px-4 py-2 text-sm font-medium text-white transition hover:bg-primary-hover"
                    >
                        Return to dashboard
                    </Link>
                </main>
            </div>
        </>
    );
}

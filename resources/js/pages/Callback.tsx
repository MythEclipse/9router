import { Suspense, useEffect, useState } from 'react';
import { useSearchParams } from '@/lib/navigation';
import Icon from '@/shared/components/Icon';

type CallbackStatus = 'processing' | 'success' | 'done' | 'manual';

function CallbackContent() {
    const searchParams = useSearchParams();
    const [status, setStatus] = useState<CallbackStatus>('processing');

    useEffect(() => {
        const code = searchParams.get('code');
        const token = searchParams.get('token');
        const state = searchParams.get('state');
        const error = searchParams.get('error');
        const errorDescription = searchParams.get('error_description');

        const callbackData = {
            code,
            token,
            state,
            error,
            errorDescription,
            fullUrl: window.location.href,
        };

        const expectedOrigins = [window.location.origin, 'http://localhost:1455'];

        if (window.opener) {
            for (const origin of expectedOrigins) {
                try {
                    window.opener.postMessage({ type: 'oauth_callback', data: callbackData }, origin);
                } catch {
                    // Ignore cross-origin target mismatch.
                }
            }
        }

        try {
            const channel = new BroadcastChannel('oauth_callback');
            channel.postMessage(callbackData);
            channel.close();
        } catch {
            // BroadcastChannel may be unavailable in restricted contexts.
        }

        try {
            localStorage.setItem('oauth_callback', JSON.stringify({ ...callbackData, timestamp: Date.now() }));
        } catch {
            // Storage may be blocked.
        }

        if (!(code || token || error)) {
            setTimeout(() => setStatus('manual'), 0);
            return;
        }

        setTimeout(() => setStatus('success'), 0);
        setTimeout(() => {
            window.close();
            setTimeout(() => setStatus('done'), 500);
        }, 1500);
    }, [searchParams]);

    return (
        <div className="flex min-h-screen items-center justify-center bg-bg">
            <div className="max-w-md p-8 text-center">
                {status === 'processing' && (
                    <>
                        <div className="mx-auto mb-4 flex size-16 items-center justify-center rounded-full bg-primary/10">
                            <Icon name="progress_activity" size={30} className="animate-spin text-primary" />
                        </div>
                        <h1 className="mb-2 text-xl font-semibold">Processing...</h1>
                        <p className="text-text-muted">Please wait while we complete the authorization.</p>
                    </>
                )}

                {(status === 'success' || status === 'done') && (
                    <>
                        <div className="mx-auto mb-4 flex size-16 items-center justify-center rounded-full bg-green-100 dark:bg-green-900/30">
                            <Icon name="check_circle" size={30} className="text-green-600" />
                        </div>
                        <h1 className="mb-2 text-xl font-semibold">Authorization Successful!</h1>
                        <p className="text-text-muted">
                            {status === 'success'
                                ? 'This window will close automatically...'
                                : 'You can close this tab now.'}
                        </p>
                    </>
                )}

                {status === 'manual' && (
                    <>
                        <div className="mx-auto mb-4 flex size-16 items-center justify-center rounded-full bg-yellow-100 dark:bg-yellow-900/30">
                            <Icon name="info" size={30} className="text-yellow-600" />
                        </div>
                        <h1 className="mb-2 text-xl font-semibold">Copy This URL</h1>
                        <p className="mb-4 text-text-muted">
                            Please copy the URL from the address bar and paste it in the application.
                        </p>
                        <div className="rounded-lg border border-border bg-surface p-3 text-left">
                            <code className="break-all text-xs">
                                {typeof window !== 'undefined' ? window.location.href : ''}
                            </code>
                        </div>
                    </>
                )}
            </div>
        </div>
    );
}

export default function Callback() {
    return (
        <Suspense
            fallback={
                <div className="flex min-h-screen items-center justify-center bg-bg">
                    <div className="p-8 text-center">
                        <div className="mx-auto mb-4 flex size-16 items-center justify-center rounded-full bg-primary/10">
                            <Icon name="progress_activity" size={30} className="animate-spin text-primary" />
                        </div>
                        <p className="text-text-muted">Loading...</p>
                    </div>
                </div>
            }
        >
            <CallbackContent />
        </Suspense>
    );
}

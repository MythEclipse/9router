import type { ReactNode } from 'react';
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
import Icon from '@/shared/components/Icon';
import { useNotificationStore } from '@/store/notificationStore';

function getToastStyle(type: string) {
    if (type === 'success') {
        return {
            wrapper: 'border-green-500/30 bg-green-500/10 text-green-600 dark:text-green-400',
            icon: 'check_circle',
        };
    }
    if (type === 'error') {
        return {
            wrapper: 'border-red-500/30 bg-red-500/10 text-red-600 dark:text-red-400',
            icon: 'error',
        };
    }
    if (type === 'warning') {
        return {
            wrapper: 'border-amber-500/30 bg-amber-500/10 text-amber-600 dark:text-amber-400',
            icon: 'warning',
        };
    }
    return {
        wrapper: 'border-blue-500/30 bg-blue-500/10 text-blue-600 dark:text-blue-400',
        icon: 'info',
    };
}

export default function RouterPageShell({ children }: { children: ReactNode }) {
    const notifications = useNotificationStore((state) => state.notifications);
    const removeNotification = useNotificationStore((state) => state.removeNotification);

    return (
        <RuntimeI18nProvider>
            <div className="fixed top-4 right-4 z-[80] flex w-[min(92vw,380px)] flex-col gap-2">
                {notifications.map((n) => {
                    const style = getToastStyle(n.type);
                    return (
                        <div
                            key={n.id}
                            className={`slide-in-right rounded-[12px] border px-3.5 py-2.5 shadow-[var(--shadow-elev)] backdrop-blur-md ${style.wrapper}`}
                        >
                            <div className="flex items-start gap-2">
                                <Icon name={style.icon} size={18} className="leading-5 shrink-0 mt-0.5" />
                                <div className="min-w-0 flex-1">
                                    {n.title ? <p className="text-xs font-semibold mb-0.5">{n.title}</p> : null}
                                    <p className="text-xs whitespace-pre-wrap break-words">{n.message}</p>
                                </div>
                                {n.dismissible ? (
                                    <button
                                        type="button"
                                        onClick={() => removeNotification(n.id)}
                                        className="text-current/70 hover:text-current"
                                        aria-label="Dismiss notification"
                                    >
                                        <Icon name="close" size={16} />
                                    </button>
                                ) : null}
                            </div>
                        </div>
                    );
                })}
            </div>
            <div className="w-full min-w-0 space-y-6">{children}</div>
        </RuntimeI18nProvider>
    );
}

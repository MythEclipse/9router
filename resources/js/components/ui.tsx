import type { ButtonHTMLAttributes, ReactNode } from 'react';
import Icon from './Icon';

export const inputClass =
    'rounded-[10px] border border-border bg-bg px-3 py-2 text-sm text-text-main outline-none transition placeholder:text-text-subtle focus:border-primary focus:ring-2 focus:ring-primary/20';

export function Card({ children, className = '' }: { children: ReactNode; className?: string }) {
    return (
        <div
            className={`rounded-[14px] border border-border bg-surface shadow-[0_1px_2px_0_rgba(0,0,0,0.04)] ${className}`}
        >
            {children}
        </div>
    );
}

export function StatCard({ label, value, icon }: { label: string; value: string | number; icon?: string }) {
    return (
        <Card className="p-4 transition hover:border-primary/40">
            <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-text-muted">{label}</span>
                {icon && <Icon name={icon} className="size-4 text-[18px] text-primary/80" />}
            </div>
            <div className="mt-2 text-2xl font-semibold tracking-tight text-text-main">
                {typeof value === 'number' ? value.toLocaleString() : value}
            </div>
        </Card>
    );
}

export function Badge({
    children,
    tone = 'default',
}: {
    children: ReactNode;
    tone?: 'default' | 'primary' | 'success' | 'danger' | 'warning';
}) {
    const styles: Record<string, string> = {
        default: 'bg-surface-2 text-text-muted border-border',
        primary: 'bg-primary/10 text-primary border-primary/20',
        success: 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 border-emerald-500/20',
        danger: 'bg-danger/10 text-danger border-danger/20',
        warning: 'bg-amber-500/10 text-amber-600 dark:text-amber-400 border-amber-500/20',
    };
    return (
        <span
            className={`inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-medium ${styles[tone]}`}
        >
            {children}
        </span>
    );
}

export function Button({
    variant = 'primary',
    className = '',
    ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
    variant?: 'primary' | 'secondary' | 'danger';
}) {
    const styles: Record<string, string> = {
        primary: 'bg-primary text-white shadow-[0_2px_12px_-2px_rgba(229,106,74,0.35)] hover:bg-primary-hover',
        secondary: 'border border-border bg-surface text-text-main hover:bg-surface-2',
        danger: 'border border-danger/25 bg-danger/10 text-danger hover:bg-danger/20',
    };
    return (
        <button
            {...props}
            className={`inline-flex items-center justify-center gap-1.5 rounded-[10px] px-3.5 py-2 text-sm font-medium transition disabled:opacity-60 ${styles[variant]} ${className}`}
        />
    );
}

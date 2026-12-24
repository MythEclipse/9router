import type { AnchorHTMLAttributes, MouseEvent } from 'react';
import { navigate } from './next-navigation';

export interface LinkProps extends Omit<AnchorHTMLAttributes<HTMLAnchorElement>, 'href'> {
    href: string | { pathname?: string; query?: Record<string, string> };
    prefetch?: boolean;
    replace?: boolean;
    scroll?: boolean;
}

export default function Link({
    href,
    prefetch: _prefetch,
    replace = false,
    scroll = true,
    onClick,
    children,
    ...rest
}: LinkProps) {
    const url =
        typeof href === 'string'
            ? href
            : `${href.pathname ?? ''}${href.query ? `?${new URLSearchParams(href.query).toString()}` : ''}`;

    function handleClick(event: MouseEvent<HTMLAnchorElement>) {
        onClick?.(event);
        if (
            event.defaultPrevented ||
            event.button !== 0 ||
            event.metaKey ||
            event.ctrlKey ||
            event.shiftKey ||
            event.altKey ||
            rest.target === '_blank' ||
            /^https?:\/\//.test(url) ||
            url.startsWith('mailto:') ||
            url.startsWith('#')
        ) {
            return;
        }
        event.preventDefault();
        navigate(url, replace);
        if (scroll) {
            window.scrollTo({ top: 0 });
        }
    }

    return (
        <a href={url} onClick={handleClick} {...rest}>
            {children}
        </a>
    );
}

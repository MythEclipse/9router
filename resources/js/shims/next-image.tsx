import type { ImgHTMLAttributes } from 'react';

export interface ImageProps extends Omit<ImgHTMLAttributes<HTMLImageElement>, 'src'> {
    src: string | { src: string };
    alt: string;
    fill?: boolean;
    unoptimized?: boolean;
    priority?: boolean;
    quality?: number;
    placeholder?: string;
    blurDataURL?: string;
    loader?: unknown;
}

export default function Image({
    src,
    alt,
    fill,
    unoptimized: _unoptimized,
    priority: _priority,
    quality: _quality,
    placeholder: _placeholder,
    blurDataURL: _blurDataURL,
    loader: _loader,
    style,
    ...rest
}: ImageProps) {
    const resolvedSrc = typeof src === 'string' ? src : (src?.src ?? '');
    const resolvedStyle = fill
        ? { position: 'absolute' as const, inset: 0, width: '100%', height: '100%', ...style }
        : style;
    return <img src={resolvedSrc} alt={alt ?? ''} style={resolvedStyle} {...rest} />;
}

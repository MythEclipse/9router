// Minimal browser replacement for `node:path` used by legacy server-only helpers
// that are pulled into the browser graph through the provider registry.
function normalize(input: string): string {
    const isAbs = input.startsWith('/');
    const parts: string[] = [];
    for (const part of input.split(/[\\/]+/)) {
        if (!part || part === '.') continue;
        if (part === '..') parts.pop();
        else parts.push(part);
    }
    return (isAbs ? '/' : '') + parts.join('/');
}

export function join(...parts: string[]): string {
    return normalize(parts.filter(Boolean).join('/'));
}

export function resolve(...parts: string[]): string {
    return normalize('/' + parts.filter(Boolean).join('/'));
}

export function dirname(input: string): string {
    const value = normalize(input);
    const idx = value.lastIndexOf('/');
    if (idx <= 0) return idx === 0 ? '/' : '.';
    return value.slice(0, idx);
}

export function basename(input: string, ext = ''): string {
    const value = normalize(input);
    const name = value.slice(value.lastIndexOf('/') + 1);
    return ext && name.endsWith(ext) ? name.slice(0, -ext.length) : name;
}

export function extname(input: string): string {
    const name = basename(input);
    const idx = name.lastIndexOf('.');
    return idx <= 0 ? '' : name.slice(idx);
}

export function isAbsolute(input: string): boolean {
    return input.startsWith('/') || /^[a-zA-Z]:[\\/]/.test(input);
}

export const sep = '/';
export const delimiter = ':';

export const posix = {
    normalize,
    join,
    resolve,
    dirname,
    basename,
    extname,
    isAbsolute,
    sep,
    delimiter,
};

export const win32 = { ...posix, sep: '\\', delimiter: ';', isAbsolute };

export default { ...posix, posix, win32 };

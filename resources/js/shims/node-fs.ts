// Browser stand-in for `node:fs` used by legacy server-only catalog readers that
// end up in the browser bundle graph. There is no local filesystem in the browser,
// so reads behave as "file not found" (the legacy callers treat that as empty).
function enoent(path: unknown): NodeJS.ErrnoException {
    const error = new Error(`ENOENT: no such file or directory, '${String(path)}'`) as NodeJS.ErrnoException;
    error.code = 'ENOENT';
    return error;
}

export function statSync(path: unknown): never {
    throw enoent(path);
}

export function readFileSync(path: unknown): never {
    throw enoent(path);
}

export function existsSync(): boolean {
    return false;
}

export function mkdirSync(): void {}

export function readdirSync(path: unknown): never {
    throw enoent(path);
}

export function writeFileSync(): void {}

export function unlinkSync(): void {}

export default {
    statSync,
    readFileSync,
    existsSync,
    mkdirSync,
    readdirSync,
    writeFileSync,
    unlinkSync,
};

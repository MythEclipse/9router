// Browser stand-in for `node:crypto`, imported only by legacy server-side API key
// helpers (`packages/db/src/shared/apiKey.ts`) that are never called from the browser.
export function createHmac() {
    throw new Error('node:crypto createHmac is server-only');
}

export function randomBytes(size: number): Uint8Array {
    return crypto.getRandomValues(new Uint8Array(size));
}

export function randomUUID(): string {
    return crypto.randomUUID();
}

export function createHash() {
    throw new Error('node:crypto createHash is server-only');
}

export default { createHmac, randomBytes, randomUUID, createHash };

// Browser replacement for the legacy server-only `node:os` imports used by the
// provider registry's Stainless header fingerprints.
const EOL = '\n';

export function arch(): string {
    if (typeof navigator !== 'undefined') {
        const ua = navigator.userAgent.toLowerCase();
        if (ua.includes('arm64') || ua.includes('aarch64')) return 'arm64';
        if (ua.includes('ia32') || ua.includes('i686')) return 'ia32';
    }
    return 'x64';
}

export function platform(): string {
    if (typeof navigator !== 'undefined') {
        const ua = navigator.userAgent.toLowerCase();
        if (ua.includes('win')) return 'win32';
        if (ua.includes('mac') || ua.includes('iphone') || ua.includes('ipad')) return 'darwin';
    }
    return 'linux';
}

export function homedir(): string {
    return '/';
}

export function tmpdir(): string {
    return '/tmp';
}

export function hostname(): string {
    return typeof location !== 'undefined' ? location.hostname : 'localhost';
}

export function type(): string {
    return platform() === 'darwin' ? 'Darwin' : platform() === 'win32' ? 'Windows_NT' : 'Linux';
}

export function release(): string {
    return '6.0.0';
}

export function cpus(): Array<{ model: string; speed: number }> {
    return [{ model: 'browser', speed: 0 }];
}

export function totalmem(): number {
    return 0;
}

export function freemem(): number {
    return 0;
}

export function loadavg(): [number, number, number] {
    return [0, 0, 0];
}

export function uptime(): number {
    return 0;
}

export function networkInterfaces(): Record<string, never> {
    return {};
}

export function userInfo(): { username: string; homedir: string; uid: number; gid: number; shell: string } {
    return { username: 'browser', homedir: homedir(), uid: -1, gid: -1, shell: '' };
}

export default {
    EOL,
    arch,
    platform,
    homedir,
    tmpdir,
    hostname,
    type,
    release,
    cpus,
    totalmem,
    freemem,
    loadavg,
    uptime,
    networkInterfaces,
    userInfo,
};

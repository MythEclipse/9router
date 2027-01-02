#!/usr/bin/env node
const { execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const REPO = 'MythEclipse/9router';
const version = require('../package.json').version;
const tag = `v${version}`;
const isWindows = process.platform === 'win32';
const binName = isWindows ? '9router.exe' : '9router';
const dest = path.join(__dirname, binName);

if (fs.existsSync(dest)) process.exit(0);

function resolveTarget() {
    const { platform, arch } = process;
    if (platform === 'linux' && arch === 'x64') return 'x86_64-unknown-linux-musl';
    if (platform === 'linux' && arch === 'arm64') return 'aarch64-unknown-linux-musl';
    if (platform === 'darwin' && arch === 'arm64') return 'aarch64-apple-darwin';
    if (platform === 'darwin' && arch === 'x64') return 'x86_64-apple-darwin';
    if (platform === 'win32' && arch === 'x64') return 'x86_64-pc-windows-msvc';
    if (platform === 'win32' && arch === 'arm64') return 'aarch64-pc-windows-msvc';
    return null;
}

const target = resolveTarget();
if (!target) {
    console.warn(`9router: unsupported platform ${process.platform}/${process.arch}; skipping binary download.`);
    process.exit(0);
}

const ext = isWindows ? 'zip' : 'tar.gz';
const archive = `9router-${tag}-${target}.${ext}`;
const baseUrl = `https://github.com/${REPO}/releases/download/${tag}`;
const archiveUrl = `${baseUrl}/${archive}`;
const sumsUrl = `${baseUrl}/SHA256SUMS.txt`;
const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), '9router-npm-'));
const archivePath = path.join(tmpDir, archive);
const sumsPath = path.join(tmpDir, 'SHA256SUMS.txt');

function download(url, outPath) {
    execFileSync('curl', ['-fsSL', '-H', 'User-Agent: 9router-npm-installer', '-o', outPath, url], {
        stdio: 'inherit',
    });
}

function verifyChecksum(filePath, fileName, manifestPath) {
    const manifest = fs.readFileSync(manifestPath, 'utf8');
    let expected = null;
    for (const line of manifest.split(/\r?\n/)) {
        const match = line.trim().match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
        if (match && match[2].trim() === fileName) {
            expected = match[1].toLowerCase();
            break;
        }
    }
    if (!expected) {
        throw new Error(`Checksum entry for ${fileName} not found in SHA256SUMS.txt`);
    }
    const actual = crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
    if (actual !== expected) {
        throw new Error(`SHA-256 mismatch for ${fileName} (expected ${expected}, got ${actual})`);
    }
}

try {
    download(archiveUrl, archivePath);
    download(sumsUrl, sumsPath);
    verifyChecksum(archivePath, archive, sumsPath);

    if (isWindows) {
        try {
            execFileSync('tar', ['-xf', archivePath, '-C', __dirname], { stdio: 'inherit' });
        } catch {
            execFileSync(
                'powershell',
                [
                    '-NoProfile',
                    '-Command',
                    `Expand-Archive -LiteralPath '${archivePath.replace(/'/g, "''")}' -DestinationPath '${__dirname.replace(/'/g, "''")}' -Force`,
                ],
                { stdio: 'inherit' },
            );
        }
    } else {
        execFileSync('tar', ['-xzf', archivePath, '-C', __dirname], { stdio: 'inherit' });
        fs.chmodSync(dest, 0o755);
    }
} catch (error) {
    console.warn(`9router: failed to download binary from ${archiveUrl}: ${error.message}`);
} finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
}

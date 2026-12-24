#!/usr/bin/env node
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');

const version = require('../package.json').version;
const arch = process.arch === 'arm64' ? 'arm64' : 'amd64';
const archive = `9router-linux-${arch}.tar.gz`;
const url = `https://github.com/MythEclipse/9router/releases/download/v${version}/${archive}`;
const dest = path.join(__dirname, '9router');

if (process.platform !== 'linux' && process.platform !== 'darwin') {
    console.log('9router: prebuilt binary download is only automated on Linux; skipping.');
    process.exit(0);
}
if (fs.existsSync(dest)) process.exit(0);

const tmp = path.join(os.tmpdir(), archive);
try {
    execFileSync('curl', ['-fsSL', '-o', tmp, url], { stdio: 'inherit' });
    execFileSync('tar', ['-xzf', tmp, '-C', __dirname], { stdio: 'inherit' });
    fs.chmodSync(dest, 0o755);
} catch (error) {
    console.warn(`9router: failed to download binary from ${url}: ${error.message}`);
}

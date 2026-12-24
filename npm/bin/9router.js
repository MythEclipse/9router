#!/usr/bin/env node
const { spawn } = require('node:child_process');
const path = require('node:path');
const fs = require('node:fs');

const binary = path.join(__dirname, process.platform === 'win32' ? '9router.exe' : '9router');
if (!fs.existsSync(binary)) {
    console.error('9router binary is missing; reinstall the package.');
    process.exit(1);
}
const child = spawn(binary, process.argv.slice(2), { stdio: 'inherit' });
child.on('exit', (code) => process.exit(code ?? 0));

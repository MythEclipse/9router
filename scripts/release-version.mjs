// Decide the next release version and write it into every manifest.
//
// The version is a single number shared by Cargo.toml (what `/api/version`
// reports via env!("CARGO_PKG_VERSION")), Cargo.lock, npm/package.json (what
// the npm wrapper downloads) and CHANGELOG.md (what the dashboard changelog
// modal reads). The release workflow runs this on every push to master, so the
// GitHub Release tag `vX.Y.Z` always equals the version the binary reports.
//
// Bump rule (conventional commits since the previous `vX.Y.Z` tag):
//   `BREAKING CHANGE:` footer or `type!:` subject -> major
//   any `feat` commit                             -> minor
//   otherwise                                     -> patch
// The result is never lower than the newest version already recorded in
// CHANGELOG.md or the manifests, so the line only ever moves forward.
//
// Prints the next version on stdout. `--write` updates the manifests.
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';

const WRITE = process.argv.includes('--write');

const git = (args) => {
    try {
        return execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
    } catch {
        return '';
    }
};

const parse = (v) => v.split('.').map(Number);
const cmp = (a, b) => {
    const pa = parse(a);
    const pb = parse(b);
    for (let i = 0; i < 3; i++) if (pa[i] !== pb[i]) return pa[i] - pb[i];
    return 0;
};
const bump = (v, kind) => {
    const [M, m, p] = parse(v);
    if (kind === 'major') return `${M + 1}.0.0`;
    if (kind === 'minor') return `${M}.${m + 1}.0`;
    return `${M}.${m}.${p + 1}`;
};

// Current manifest versions. Drift is refused: two manifests disagreeing means
// one was bumped without the other and the release would publish a wrong number.
const cargoToml = readFileSync('Cargo.toml', 'utf8');
const cargoVersion = (cargoToml.match(/^version = "([^"]+)"/m) || [])[1];
const npmPkgPath = 'npm/package.json';
const npmPkg = JSON.parse(readFileSync(npmPkgPath, 'utf8'));
if (!cargoVersion) throw new Error('Cargo.toml has no version');

// The current Cargo version is authoritative when it is ahead of the last
// release: developers can intentionally bump manifests before creating a tag.
// Refuse only when the npm wrapper is ahead of the Rust package.
if (cmp(npmPkg.version, cargoVersion) > 0) {
    throw new Error(`npm wrapper version ${npmPkg.version} is ahead of Cargo.toml ${cargoVersion}`);
}

// Highest version already recorded anywhere: a pushed v-tag or a CHANGELOG heading.
const tags = git(['tag', '--list', 'v[0-9]*'])
    .split('\n')
    .map((t) => t.trim().replace(/^v/, ''))
    .filter((v) => /^\d+\.\d+\.\d+$/.test(v));
const changelog = readFileSync('CHANGELOG.md', 'utf8');
const changelogVersions = [...changelog.matchAll(/^# v(\d+\.\d+\.\d+)/gm)].map((m) => m[1]);
const recorded = [...tags, ...changelogVersions].sort(cmp);
const floor = recorded.length ? recorded[recorded.length - 1] : cargoVersion;

// Bump kind from the commits since the last v-tag.
const lastTag = tags.length ? `v${tags.sort(cmp)[tags.length - 1]}` : '';
const log = git(
    lastTag ? ['log', `${lastTag}..HEAD`, '--format=%s%x00%b%x01'] : ['log', '-40', '--format=%s%x00%b%x01'],
);
let kind = 'patch';
for (const entry of log.split('\x01')) {
    const [subject = '', body = ''] = entry.split('\x00');
    const subj = subject.trim();
    if (!subj) continue;
    if (/^[a-zA-Z]+(\([^)]*\))?!:/.test(subj) || /BREAKING[ -]CHANGE:/.test(body)) {
        kind = 'major';
        break;
    }
    if (/^feat(\([^)]*\))?:/.test(subj) && kind !== 'major') kind = 'minor';
}

let next = bump(floor, kind);
if (cmp(cargoVersion, next) > 0) next = cargoVersion;

if (WRITE) {
    // Cargo.toml: the [package] version is the first top-level `version = "..."`.
    writeFileSync('Cargo.toml', cargoToml.replace(/^version = "[^"]+"/m, `version = "${next}"`));

    // Cargo.lock: the nine-router package block.
    const lock = readFileSync('Cargo.lock', 'utf8');
    const updatedLock = lock.replace(/(name = "nine-router"\nversion = ")[^"]+(")/, `$1${next}$2`);
    if (updatedLock === lock) throw new Error('Cargo.lock has no nine-router package block');
    writeFileSync('Cargo.lock', updatedLock);

    npmPkg.version = next;
    writeFileSync(npmPkgPath, `${JSON.stringify(npmPkg, null, 4)}\n`);
}

console.log(next);

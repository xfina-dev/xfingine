// Builds the npm package into wasm/pkg:
//
//   xfingine            every engine in one module
//   xfingine/<engine>   one engine in a module of its own, so a page that needs
//                       only `funding` does not download the others
//
// The engines are the features in wasm/Cargo.toml, so a new one is picked up
// without a change here. Run it with `node wasm/build.mjs`.
import { execFileSync } from 'node:child_process';
import { readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const here = import.meta.dirname;
const pkg = join(here, 'pkg');

const metadata = JSON.parse(execFileSync(
  'cargo', ['metadata', '--no-deps', '--format-version', '1'],
  { cwd: here, encoding: 'utf8', maxBuffer: 1 << 26 },
));
const crate = metadata.packages.find((p) => p.name === 'xfingine-wasm');
const engines = Object.keys(crate.features).filter((name) => name !== 'default').sort();

const build = (outDir, outName, cargoArgs = []) => execFileSync(
  'wasm-pack',
  ['build', '--release', '--target', 'web', '--out-dir', outDir, '--out-name', outName, '--', ...cargoArgs],
  { cwd: here, stdio: 'inherit' },
);

rmSync(pkg, { recursive: true, force: true });
build('pkg', 'xfingine');
for (const engine of engines) {
  build(`pkg/${engine}`, engine, ['--no-default-features', '--features', engine]);
  // wasm-pack writes a whole package each time. Only the outer one is
  // published, and its .gitignore of `*` would leave this folder out of it.
  for (const extra of ['.gitignore', 'package.json', 'README.md', 'LICENSE']) {
    rmSync(join(pkg, engine, extra), { force: true });
  }
}

const manifestPath = join(pkg, 'package.json');
const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
// The crate is xfingine-wasm (a workspace cannot hold two packages named
// xfingine), but the npm package is plain xfingine.
manifest.name = 'xfingine';
manifest.files.push(...engines);
manifest.exports = {
  '.': { types: './xfingine.d.ts', default: './xfingine.js' },
  ...Object.fromEntries(engines.map((engine) => [
    `./${engine}`, { types: `./${engine}/${engine}.d.ts`, default: `./${engine}/${engine}.js` },
  ])),
  // Files reached by path, such as xfingine/xfingine_bg.wasm, as before
  // `exports` existed.
  './*': './*',
};
writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);

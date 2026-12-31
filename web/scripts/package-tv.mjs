// Packages the LG and Samsung TV apps from the server picker built into
// dist-tv (`vite build --config vite.tv.config.ts`):
//
//   apps/webos/build/app/   the LG app's files, and next to it the .ipk,
//                           made with LG's ares-package (fetched by npx)
//   apps/tizen/build/app/   the Samsung app's files; with --wgt and the
//                           Samsung `tizen` CLI on PATH, signed with the
//                           TIZEN_PROFILE security profile into a .wgt
//
// The version comes from web/package.json. Icons come from branding/.
//
//   node scripts/package-tv.mjs [--no-ipk] [--wgt]

import { execFileSync } from 'node:child_process';
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ARES_CLI = '@webos-tools/cli@3.2.6';

const web = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const root = resolve(web, '..');
const picker = join(web, 'dist-tv');
const args = new Set(process.argv.slice(2));
const version = JSON.parse(readFileSync(join(web, 'package.json'), 'utf8')).version;

if (!existsSync(join(picker, 'tv.html'))) {
  console.error('dist-tv/tv.html is missing: run `vite build --config vite.tv.config.ts` first.');
  process.exit(1);
}

/** Copies the picker into apps/<tv>/build/app as index.html plus its assets. */
function stage(tv) {
  const build = join(root, 'apps', tv, 'build');
  const app = join(build, 'app');
  rmSync(build, { recursive: true, force: true });
  mkdirSync(app, { recursive: true });
  copyFileSync(join(picker, 'tv.html'), join(app, 'index.html'));
  cpSync(join(picker, 'assets'), join(app, 'assets'), { recursive: true });
  return { build, app };
}

function copyIcon(from, app, name = from.split('/').pop()) {
  const path = join(root, 'branding', 'png', from);
  if (!existsSync(path)) {
    console.error(`${path} is missing (the icons are made by branding/export.py).`);
    process.exit(1);
  }
  copyFileSync(path, join(app, name));
}

// ----- LG webOS -----

const webos = stage('webos');
const appinfo = JSON.parse(readFileSync(join(root, 'apps', 'webos', 'appinfo.json'), 'utf8'));
appinfo.version = version;
writeFileSync(join(webos.app, 'appinfo.json'), `${JSON.stringify(appinfo, null, 2)}\n`);
for (const icon of [appinfo.icon, appinfo.largeIcon, appinfo.splashBackground]) copyIcon(`webos/${icon}`, webos.app);
console.log(`LG webOS app: ${webos.app}`);

if (!args.has('--no-ipk')) {
  execFileSync(
    'npx',
    ['--yes', '--package', ARES_CLI, 'ares-package', '--no-minify', '--outdir', webos.build, webos.app],
    { stdio: 'inherit', shell: process.platform === 'win32' },
  );
  const ipk = readdirSync(webos.build).filter((name) => name.endsWith('.ipk'))[0];
  if (!ipk) {
    console.error('ares-package made no .ipk');
    process.exit(1);
  }
  const named = `watchip-app-lg-${version}.ipk`;
  renameSync(join(webos.build, ipk), join(webos.build, named));
  console.log(`LG webOS package: ${join(webos.build, named)}`);
}

// ----- Samsung Tizen -----

const tizen = stage('tizen');
const config = readFileSync(join(root, 'apps', 'tizen', 'config.xml'), 'utf8').replace(
  /(<widget\b[^>]*\bversion=")[^"]*(")/,
  `$1${version}$2`,
);
writeFileSync(join(tizen.app, 'config.xml'), config);
copyIcon('tizen/icon-512x423.png', tizen.app, 'icon.png');
console.log(`Samsung Tizen app: ${tizen.app}`);

if (args.has('--wgt')) {
  const profile = process.env.TIZEN_PROFILE;
  if (!profile) {
    console.error('Set TIZEN_PROFILE to the Tizen Studio security profile that signs the app.');
    process.exit(1);
  }
  execFileSync('tizen', ['package', '-t', 'wgt', '-s', profile, '--', tizen.app], {
    stdio: 'inherit',
    shell: process.platform === 'win32',
  });
  const wgt = readdirSync(tizen.app).filter((name) => name.endsWith('.wgt'))[0];
  if (wgt) {
    const named = `watchip-tizen-${version}.wgt`;
    renameSync(join(tizen.app, wgt), join(tizen.build, named));
    console.log(`Samsung Tizen package: ${join(tizen.build, named)}`);
  }
}

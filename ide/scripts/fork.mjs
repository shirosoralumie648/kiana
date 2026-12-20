// Kiana's product overlay runs on a source checkout and on the matching
// platform build. A changed upstream file must be reviewed before rebasing.
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, mkdirSync, cpSync, copyFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

export const root = fileURLToPath(new URL('../', import.meta.url));
export const lock = JSON.parse(readFileSync(join(root, 'upstream.lock.json'), 'utf8'));
export const sourcePath = 'src/vs/workbench/browser/workbench.contribution.ts';
const output = 'vs/workbench/workbench.desktop.main.js';
const issueUrl = 'https://github.com/shirosoralumie648/kiana/issues';
export const sha256 = (data) => createHash('sha256').update(data).digest('hex');
const json = (path) => JSON.parse(readFileSync(path, 'utf8'));
const save = (path, data) => writeFileSync(path, JSON.stringify(data, null, 2) + '\n');

function once(text, before, after) {
  assert(
    text.includes(before) && text.indexOf(before) === text.lastIndexOf(before),
    'Expected one secondary sidebar registration. Review the upstream change.',
  );
  return text.replace(before, after);
}

// Patch the permission-independent layout only. Activation of a host
// remains gated on Workspace Trust, including after a window reload.
export function patchSource(source) {
  const sha = createHash('sha1')
    .update('blob ' + Buffer.byteLength(source) + '\0')
    .update(source)
    .digest('hex');
  assert.equal(sha, lock.source.workbench, 'Code - OSS workbench source has changed');
  const key = "'workbench.secondarySideBar.defaultVisibility'";
  const start = source.indexOf(key);
  assert(start >= 0);
  const end = source.indexOf("'description'", start);
  return (
    source.slice(0, start) +
    once(source.slice(start, end), "'default': 'visibleInWorkspace'", "'default': 'visible'") +
    source.slice(end)
  );
}

function patchBundle(app, product, patched, platform) {
  const file = join(app, 'out', output);
  const bytes = readFileSync(file);
  assert.equal(sha256(bytes), lock.distribution.platforms[platform].workbenchSha256);
  const checksum = (data) => createHash('sha256').update(data).digest('base64').replace(/=+$/, '');
  assert.equal(product.checksums[output], checksum(bytes));
  const key = 'workbench.secondarySideBar.defaultVisibility';
  const next = patched.slice(patched.indexOf("'" + key + "'")).match(/'default': '(\w+)'/)?.[1];
  assert.equal(next, 'visible');
  const prefix =
    '"' +
    key +
    '":{type:"string",enum:["hidden","visibleInWorkspace","visible","maximizedInWorkspace","maximized"],default:';
  const changed = once(bytes.toString(), prefix + '"visibleInWorkspace"', prefix + JSON.stringify(next));
  writeFileSync(file, changed);
  product.checksums[output] = checksum(changed);
}

export function productDefaults(product) {
  // This Code - OSS baseline accesses defaultChatAgent unconditionally.
  // Keep its schema, disable setup UI through configurationDefaults and
  // do not install a chat provider or use it to execute Kiana requests.
  for (const key of [
    'darwinProfileUUID',
    'darwinProfilePayloadUUID',
    'win32ContextMenu',
    'win32x64AppId',
    'win32x64UserAppId',
    'win32arm64AppId',
    'win32arm64UserAppId',
    'win32AppId',
    'win32UserAppId',
    'enableCrashReporter',
    'crashReporter',
    'appCenter',
    'aiConfig',
    'aiKey',
    'ariaKey',
    'updateUrl',
    'downloadUrl',
    'releaseNotesUrl',
    'serverDownloadUrlTemplate',
    'tunnelApplicationConfig',
    'agentsTelemetryAppName',
    'voiceWsUrl',
    'twitterUrl',
    'introductoryVideosUrl',
    'tipsAndTricksUrl',
    'extensionsGallery',
    'extensionRecommendations',
    'configurationSync.store',
  ]) {
    delete product[key];
  }
  return Object.assign(product, {
    nameShort: 'Kiana',
    nameLong: 'Kiana IDE',
    applicationName: 'kiana-ide',
    dataFolderName: '.kiana-ide',
    sharedDataFolderName: '.kiana-ide-shared',
    serverApplicationName: 'kiana-ide-server',
    serverDataFolderName: '.kiana-ide-server',
    tunnelApplicationName: 'kiana-ide-tunnel',
    urlProtocol: 'kiana-ide',
    darwinBundleIdentifier: 'org.kiana.ide',
    win32MutexName: 'kiana-ide',
    win32DirName: 'Kiana IDE',
    win32NameVersion: 'Kiana IDE',
    win32RegValueName: 'Kiana IDE',
    win32AppUserModelId: 'Kiana.IDE',
    win32ShellNameShort: 'Kiana IDE',
    win32TunnelServiceMutex: 'kiana-ide-tunnelservice',
    win32TunnelMutex: 'kiana-ide-tunnel',
    linuxDesktopName: 'kiana-ide',
    linuxIconName: 'kiana-ide',
    enableTelemetry: false,
    enableCrashReporter: false,
    builtInExtensionsEnabledWithAutoUpdates: [],
    extensionsGallery: {
      serviceUrl: 'https://open-vsx.org/vscode/gallery',
      itemUrl: 'https://open-vsx.org/vscode/item',
      latestUrlTemplate: 'https://open-vsx.org/vscode/gallery/{publisher}/{name}/latest',
      controlUrl:
        'https://raw.githubusercontent.com/EclipseFdn/publish-extensions/refs/heads/master/extension-control/extensions.json',
    },
    reportIssueUrl: issueUrl,
    requestFeatureUrl: issueUrl,
    documentationUrl: 'https://github.com/shirosoralumie648/kiana/tree/integration-hardening/docs/wiki',
    kianaUpstream: lock.source.commit,
  });
}

export function applyBrand(app, built) {
  // The optimizer hoists CSS resources into out/media. Source and bundled
  // paths must both carry the product mark, including high contrast themes.
  const logo = join(root, '../cloud/web/kiana.svg');
  const source = join(app, built ? 'out' : 'src', 'vs/workbench/browser');
  const mark = join(source, 'media/code-icon.svg');
  copyFileSync(logo, mark);
  if (built) {
    for (const name of ['code-icon.svg', 'vscode-icon.svg'])
      copyFileSync(logo, join(app, 'out/media', name));
  }
  for (const theme of ['dark', 'light', 'hcDark', 'hcLight']) {
    const name = 'letterpress-' + theme + '.svg';
    copyFileSync(logo, join(source, 'parts/editor/media', name));
    if (built) copyFileSync(logo, join(app, 'out/media', name));
  }
}

export function applyFork(app, patched, bin, built, platform = process.platform + '-' + process.arch) {
  const productPath = join(app, 'product.json');
  const pkgPath = join(app, 'package.json');
  const product = json(productPath);
  if (built) {
    assert.equal(product.version, lock.distribution.tag);
    assert.equal(product.applicationName, 'codium');
    patchBundle(app, product, patched, platform);
  } else {
    writeFileSync(join(app, sourcePath), patched);
  }
  save(productPath, productDefaults(product));
  save(pkgPath, { ...json(pkgPath), name: 'kiana-ide', productName: 'Kiana IDE' });
  applyBrand(app, built);
  const png = join(root, '../cloud/web/kiana-512.png');
  mkdirSync(join(app, 'resources/linux'), { recursive: true });
  copyFileSync(png, join(app, 'resources/linux/code.png'));
  const target = join(app, 'extensions/kiana');
  mkdirSync(target, { recursive: true });
  for (const part of ['package.json', 'media', 'out']) {
    cpSync(join(root, 'extension', part), join(target, part), { recursive: true });
  }
  cpSync(bin, join(target, 'bin'), { recursive: true, verbatimSymlinks: true });
  copyFileSync(join(root, '../cloud/web/kiana.svg'), join(target, 'media/kiana.svg'));
  copyFileSync(join(root, 'upstream.lock.json'), join(target, 'upstream.lock.json'));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  assert(
    process.argv.length === 4,
    'node scripts/fork.mjs <clean Code - OSS checkout> <prepared Kiana bin>',
  );
  const app = resolve(process.argv[2]);
  applyFork(app, patchSource(readFileSync(join(app, sourcePath), 'utf8')), resolve(process.argv[3]), false);
}

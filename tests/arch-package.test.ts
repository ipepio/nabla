// Release packaging contract for the native Arch package built from the .deb.
// The package name and metadata are what the Arch-native updater selects, so
// they travel with the updater tests.
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  archPackageFilename,
  containerScript,
  normalizeVersion,
  renderPkgbuild,
} from "../scripts/build-arch-package.mjs";

test("names the native Arch package and rejects unsafe versions", () => {
  assert.equal(normalizeVersion(" v0.5.0 "), "0.5.0");
  assert.equal(
    archPackageFilename("v0.5.0"),
    "nabla-bin-0.5.0-1-x86_64.pkg.tar.zst",
  );
  assert.throws(() => normalizeVersion("0.5.0/../../evil"));
  assert.throws(() => normalizeVersion("0.5.0 beta"));
});

test("PKGBUILD carries Arch metadata and repacks the deb payload with its runtime", () => {
  const pkgbuild = renderPkgbuild("0.5.0");
  assert.match(pkgbuild, /^pkgname=nabla-bin$/m);
  assert.match(pkgbuild, /^pkgver=0\.5\.0$/m);
  assert.match(pkgbuild, /^pkgrel=1$/m);
  assert.match(pkgbuild, /^arch=\('x86_64'\)$/m);
  assert.match(pkgbuild, /^license=\('Apache-2\.0'\)$/m);
  assert.match(pkgbuild, /^provides=\('nabla'\)$/m);
  assert.match(pkgbuild, /^conflicts=\('nabla'\)$/m);
  assert.match(pkgbuild, /^options=\('!strip' '!debug'\)$/m);
  assert.match(pkgbuild, /^PKGEXT='\.pkg\.tar\.zst'$/m);
  assert.ok(pkgbuild.includes("source=('nabla.deb' 'install-arch-update')"));
  assert.ok(pkgbuild.includes('install -Dm755 "$srcdir/install-arch-update" "$pkgdir/usr/lib/nabla/install-arch-update"'));
  assert.match(pkgbuild, /bsdtar -xf "\$srcdir\/nabla\.deb"/);
  assert.match(
    pkgbuild,
    /bsdtar -xf "\$\{data_archives\[0\]\}" -C "\$pkgdir"/,
  );
});

test("container build uses unprivileged makepkg and verifies metadata and bundled runtime", () => {
  const script = containerScript("0.5.0");
  assert.match(script, /useradd -m builder/);
  assert.match(script, /runuser -u builder/);
  assert.match(script, /makepkg --noconfirm --nodeps --cleanbuild/);
  assert.match(script, /nabla-bin-0\.5\.0-1-x86_64\.pkg\.tar\.zst/);
  assert.match(script, /usr\/bin\/nabla\$/);
  assert.match(script, /pi-runtime\/bin\/node\$/);
  assert.match(script, /pkgname = nabla-bin/);
  assert.ok(script.includes("'pkgver = 0.5.0-1'"));
  assert.match(script, /arch = x86_64/);
});

import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import ts from 'typescript';

const output = ts.transpileModule(readFileSync(new URL('../src/lib/appearance.ts', import.meta.url), 'utf8'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
}).outputText;
const appearance = await import(`data:text/javascript;base64,${Buffer.from(output).toString('base64')}`);

test('theme mode normalization accepts light/dark and defaults invalid values to system', () => {
  assert.equal(appearance.normalizeThemeMode('light'), 'light');
  assert.equal(appearance.normalizeThemeMode('dark'), 'dark');
  assert.equal(appearance.normalizeThemeMode('system'), 'system');
  assert.equal(appearance.normalizeThemeMode(''), 'system');
  assert.equal(appearance.normalizeThemeMode(null), 'system');
  assert.equal(appearance.normalizeThemeMode('sepia'), 'system');
});

test('accent normalization keeps valid presets and defaults to amber', () => {
  for (const preset of ['amber', 'ocean', 'coral', 'jade']) {
    assert.equal(appearance.normalizeAccent(preset), preset);
  }
  assert.equal(appearance.normalizeAccent('purple'), 'amber');
  assert.equal(appearance.normalizeAccent(undefined), 'amber');
});

test('meta color-scheme and theme-color match selected mode and system preference', () => {
  assert.equal(appearance.metaColorSchemeFor('system'), 'light dark');
  assert.equal(appearance.metaColorSchemeFor('light'), 'light');
  assert.equal(appearance.metaColorSchemeFor('dark'), 'dark');

  assert.equal(appearance.themeColorFor('system', true), '#0c0e13');
  assert.equal(appearance.themeColorFor('system', false), '#eef0f4');
  assert.equal(appearance.themeColorFor('dark', false), '#0c0e13');
  assert.equal(appearance.themeColorFor('light', true), '#eef0f4');
});

test('accent presets include complete swatch metadata and labels', () => {
  assert.equal(appearance.ACCENT_PRESETS.length, 4);
  for (const preset of appearance.ACCENT_PRESETS) {
    assert.ok(preset.id && preset.label);
    assert.match(preset.swatchLight, /^#[0-9a-f]{6}$/i);
    assert.match(preset.swatchDark, /^#[0-9a-f]{6}$/i);
  }
});

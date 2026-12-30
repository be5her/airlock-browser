import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { betaVersion, bump, latestStable, parseVersion, pullLevel, releaseLevel, releaseNotes } from './versioning.mjs';

const pull = (number, title, labels = [], headRef = 'claude/x') => ({ number, title, labels, headRef });

describe('versions', () => {
  it('parses plain, v-prefixed and prerelease versions', () => {
    assert.deepEqual(parseVersion('v1.2.3'), { major: 1, minor: 2, patch: 3, prerelease: null });
    assert.deepEqual(parseVersion('0.3.1-beta.12'), { major: 0, minor: 3, patch: 1, prerelease: 'beta.12' });
    assert.equal(parseVersion('release-1'), null);
  });

  it('finds the highest stable tag, ignoring betas and other tags', () => {
    assert.equal(latestStable(['v0.1.0', 'v0.10.0', 'v0.9.0', 'v0.11.1-beta.3', 'nightly', 'x1.0.0']), '0.10.0');
    assert.equal(latestStable(['v0.1.1-beta.1']), null);
    assert.equal(latestStable([]), null);
  });

  it('numbers betas after the next patch, so any stable bump sorts above them', () => {
    assert.equal(betaVersion('0.3.0', 7), '0.3.1-beta.7');
    assert.equal(betaVersion(null, 1), '0.0.1-beta.1');
    assert.throws(() => betaVersion('0.3.0', 0));
    assert.throws(() => betaVersion('0.3.1-beta.2', 1));
  });

  it('bumps each part and resets the lower ones', () => {
    assert.equal(bump('0.3.4', 'patch'), '0.3.5');
    assert.equal(bump('0.3.4', 'minor'), '0.4.0');
    assert.equal(bump('0.3.4', 'major'), '1.0.0');
    assert.equal(bump(null, 'minor'), '0.1.0');
  });
});

describe('bump level', () => {
  it('reads labels first, then branch names and conventional titles', () => {
    assert.equal(pullLevel(pull(1, 'Drop the v1 store', ['breaking'])), 'major');
    assert.equal(pullLevel(pull(2, 'Kube view', ['enhancement'])), 'minor');
    assert.equal(pullLevel(pull(3, 'New palette', ['design'])), 'minor');
    assert.equal(pullLevel(pull(4, 'Kube view', [], 'feat/kube')), 'minor');
    assert.equal(pullLevel(pull(5, 'feat(mock): delays')), 'minor');
    assert.equal(pullLevel(pull(6, 'fix!: rename the config file')), 'major');
    assert.equal(pullLevel(pull(7, 'Teleport: fix login loop', ['bug'], 'fix/login')), 'patch');
    assert.equal(pullLevel(pull(8, 'Rename master to main')), 'patch');
  });

  it('takes the largest change merged since the last release', () => {
    const pulls = [pull(4, 'Fix release script', ['bug']), pull(6, 'Kube view', ['enhancement']), pull(5, 'Rename master to main')];
    assert.deepEqual(releaseLevel('0.3.0', pulls), { level: 'minor', reason: 'new feature in #6 Kube view' });
    assert.equal(releaseLevel('0.3.0', [pull(4, 'Fix', ['bug'])]).level, 'patch');
    assert.equal(releaseLevel('0.3.0', []).level, 'patch');
  });

  it('keeps 0.x on minor for breaking changes, and bumps major from 1.0 on', () => {
    const breaking = [pull(9, 'New storage layout', ['breaking'])];
    assert.equal(releaseLevel('0.3.0', breaking).level, 'minor');
    assert.equal(releaseLevel('1.2.0', breaking).level, 'major');
  });

  it('lets a release:* label on the pull request into stable decide', () => {
    const pulls = [pull(6, 'Kube view', ['enhancement'])];
    assert.equal(releaseLevel('0.3.0', pulls, ['release:major']).level, 'major');
    assert.equal(releaseLevel('0.3.0', pulls, ['Release:Patch']).level, 'patch');
    assert.equal(releaseLevel('0.3.0', pulls, ['release:huge', 'bug']).level, 'minor');
  });
});

describe('release notes', () => {
  it('groups pull requests by label, skips skip-changelog and links the comparison', () => {
    const notes = releaseNotes({
      repo: 'be5her/airlock-browser',
      version: '0.4.0',
      previous: '0.3.0',
      pulls: [pull(4, 'Fix release script', ['bug']), pull(6, 'Kube view', ['enhancement']), pull(5, 'Rename master to main'), pull(7, 'Bump deps', ['skip-changelog'])],
    });
    assert.equal(
      notes,
      [
        '### New',
        '',
        '- Kube view (#6)',
        '',
        '### Fixes',
        '',
        '- Fix release script (#4)',
        '',
        '### Other changes',
        '',
        '- Rename master to main (#5)',
        '',
        '**Full changelog**: https://github.com/be5her/airlock-browser/compare/v0.3.0...v0.4.0',
        '',
      ].join('\n'),
    );
  });

  it('says so when nothing user-visible merged', () => {
    assert.equal(releaseNotes({ repo: 'o/r', version: '0.1.0', previous: null, pulls: [] }), 'Maintenance release.\n');
  });
});

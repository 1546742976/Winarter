#!/bin/bash
# Only the release job has repository write permission. Publication starts
# after all three runners have verified their native artifacts.
set -euo pipefail
test "$GITHUB_ACTIONS" = true
tag="$(node scripts/packages.mjs version)"
case "$GITHUB_REF" in
  refs/heads/main|"refs/tags/$tag") ;;
  *) echo "Not a release ref"; exit 1 ;;
esac
commit="$(git rev-parse HEAD)"
if git show-ref --tags --verify --quiet "refs/tags/$tag"; then
  if [[ "$(git rev-list -1 "$tag")" != "$commit" ]]; then
    echo "$tag already belongs to a different commit. Existing releases are immutable."
    exit 0
  fi
  if [[ "$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null || true)" == false ]]; then
    echo "$tag has already been published."
    exit 0
  fi
fi
node scripts/packages.mjs verify
(cd release && sha256sum Winarter-* > SHA256SUMS.txt && sha256sum -c SHA256SUMS.txt)
if ! git show-ref --tags --verify --quiet "refs/tags/$tag"; then
  test "$GITHUB_REF" = refs/heads/main
  git -c user.name="github-actions[bot]" -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
    tag -a "$tag" -m "Winarter $tag" "$commit"
  git push origin "refs/tags/$tag"
fi
if ! gh release view "$tag" > /dev/null 2>&1; then
  gh release create "$tag" --verify-tag --draft --title "Winarter $tag" --notes-file RELEASE.md
fi
test "$(gh release view "$tag" --json isDraft --jq .isDraft)" = true
gh release upload "$tag" release/Winarter-* release/SHA256SUMS.txt --clobber
gh release view "$tag" --json assets > "$RUNNER_TEMP/assets.json"
node --input-type=module <<'JS'
import {readFileSync,readdirSync,statSync} from 'node:fs';
import {join} from 'node:path';
import {strict as assert} from 'node:assert';
const {assets}=JSON.parse(readFileSync(join(process.env.RUNNER_TEMP,'assets.json'),'utf8'));
const files=readdirSync('release');
assert.equal(files.length,6);
assert.equal(assets.length,files.length);
for(const file of files){
  const asset=assets.find(a=>a.name===file);
  assert.ok(asset && asset.state==='uploaded',file);
  assert.equal(asset.size,statSync(join('release',file)).size,file);
}
JS
latest="$(gh api --paginate --slurp 'repos/{owner}/{repo}/releases?per_page=100' | node scripts/release-order.mjs "$tag")"
[[ "$latest" == true || "$latest" == false ]]
gh release edit "$tag" --draft=false "--latest=$latest"
test "$(gh release view "$tag" --json isDraft --jq .isDraft)" = false
gh release view "$tag" --json url --jq .url

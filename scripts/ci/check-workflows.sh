#!/usr/bin/env bash
# Workflow policy check, run by the deps-audit job in ci.yml.
#
# Fails when:
#   - a workflow file exists that is not on the allow-list below (a new
#     workflow must be added here on purpose, in review);
#   - a `uses:` is not pinned to a full 40-character commit SHA
#     (local `./` actions are allowed);
#   - a workflow runs on pull_request_target or checks out refs/pull/*;
#   - a workflow downloads with curl or wget without a sha256 check in the
#     same step.
#
# Usage: scripts/ci/check-workflows.sh [workflows-dir]
set -euo pipefail

dir="${1:-.github/workflows}"
allowed="ci.yml playwright.yml sbom.yml verify-build.yml"
fail=0

err() {
  echo "::error file=$1::$2"
  fail=1
}

shopt -s nullglob
for f in "$dir"/*.yml "$dir"/*.yaml; do
  name="$(basename "$f")"
  case " $allowed " in
    *" $name "*) ;;
    *) err "$f" "workflow is not on the allow-list in scripts/ci/check-workflows.sh" ;;
  esac

  # Every `uses:` must be a local action or owner/repo[/path]@<40-hex SHA>.
  while IFS= read -r line; do
    ref="$(printf '%s' "$line" | sed -E 's/^[^u]*uses:[[:space:]]*//; s/[[:space:]]*(#.*)?\r?$//; s/^["'\'']//; s/["'\'']$//')"
    case "$ref" in
      ./*) continue ;;
    esac
    if ! printf '%s' "$ref" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40}$'; then
      err "$f" "action not pinned to a commit SHA: $ref"
    fi
  done < <(grep -E '^[[:space:]-]*uses:' "$f" || true)

  if grep -Eq '^[[:space:]]*pull_request_target[[:space:]]*:?' "$f"; then
    err "$f" "pull_request_target is not allowed"
  fi
  if grep -Eq 'refs/pull/' "$f"; then
    err "$f" "checking out refs/pull/* is not allowed"
  fi

  # A curl/wget download must be checked with sha256 in the same step.
  awk -v file="$f" '
    function flush() {
      if (step ~ /(^|[^A-Za-z0-9_-])(curl|wget)[[:space:]]/ && step !~ /sha256/) {
        printf "::error file=%s::curl/wget without a sha256 check in step starting at line %d\n", file, start
        bad = 1
      }
      step = ""
    }
    /^[[:space:]]*- / { flush(); start = NR }
    { sub(/\r$/, ""); if ($0 !~ /^[[:space:]]*#/) step = step "\n" $0 }
    END { flush(); exit bad }
  ' "$f" || fail=1
done

if [ "$fail" -ne 0 ]; then
  echo "Workflow policy check failed." >&2
  exit 1
fi
echo "Workflow policy check passed."

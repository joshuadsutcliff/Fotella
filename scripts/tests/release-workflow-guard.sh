#!/usr/bin/env bash

set -uo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
guard="$root/.github/scripts/release-workflow-guard.rb"
fixtures="$root/scripts/tests/fixtures/release-workflow"
failures=0

expect_pass() {
    local fixture="$1"
    if ruby "$guard" "$fixtures/$fixture"
    then
        echo "PASS $fixture"
    else
        echo "FAIL $fixture"
        failures=$((failures + 1))
    fi
}

expect_fail() {
    local fixture="$1"
    if ruby "$guard" "$fixtures/$fixture"
    then
        echo "FAIL $fixture"
        failures=$((failures + 1))
    else
        echo "PASS $fixture"
    fi
}

expect_pass permitted.yml
# The real workflow must pass, and a copy with one added publish step must fail.
if ruby "$guard" "$root/.github/workflows/release.yml"
then
    echo "PASS release.yml"
else
    echo "FAIL release.yml"
    failures=$((failures + 1))
fi
expect_fail unauthorized-publish-step.yml
expect_fail unauthorized-cargo-job.yml
expect_fail unauthorized-build-script-job.yml
expect_fail malformed.yml
# Partial job sets and missing needs are tampering (contract-guard must gate every build job).
expect_fail partial-guard-only.yml
expect_fail tamper-removed-job.yml
expect_fail tamper-missing-needs.yml
expect_fail tamper-feed-ungated.yml
# The signing keychain must not be unlocked before cargo builds the app.
expect_fail tamper-cert-before-build.yml

if [[ $failures -ne 0 ]]
then
    echo "release-workflow-guard: $failures fixture failures"
    exit 1
fi

echo "release-workflow-guard: all fixtures passed"

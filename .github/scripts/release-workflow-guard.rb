#!/usr/bin/env ruby

require "psych"

class ContractError < StandardError
end

# The approved macos-dmg job, compared exactly against the workflow.
EXPECTED_MACOS_DMG = Psych.safe_load(<<~'YAML', aliases: false).freeze
  # Josh-approved 2026-11-11: build the macOS DMG on a GitHub-hosted runner.
  # With MACOS_CERT_P12_BASE64 empty the job builds the ad-hoc, unsigned DMG.
  # With it set the job signs with Developer ID, notarizes and staples the app
  # and the DMG, and uploads the DMG and the updater .app.tar.gz.
  runs-on: macos-latest
  timeout-minutes: 120
  env:
    MACOS_CERT_P12_BASE64: ${{ secrets.MACOS_CERT_P12_BASE64 }}
    MACOS_CERT_PASSWORD: ${{ secrets.MACOS_CERT_PASSWORD }}
    APPLE_ID: ${{ secrets.APPLE_ID }}
    APPLE_APP_PASSWORD: ${{ secrets.APPLE_APP_PASSWORD }}
    APPLE_TEAM_ID: ${{ secrets.APPLE_TEAM_ID }}
  steps:
    - name: Checkout
      uses: actions/checkout@v4
    - name: Install the Rust toolchain from rust-toolchain.toml
      shell: bash
      run: |
        rustup toolchain install
        rustc --version
        cargo --version
    - name: Build the DMG
      if: env.MACOS_CERT_P12_BASE64 == ''
      shell: bash
      run: bash packaging/macos/build-dmg.sh --root "$GITHUB_WORKSPACE" --out "$RUNNER_TEMP"
    - name: Upload the DMG
      if: env.MACOS_CERT_P12_BASE64 == ''
      uses: actions/upload-artifact@v4
      with:
        name: fotella-macos-dmg
        path: ${{ runner.temp }}/*.dmg
        if-no-files-found: error
    - name: Import the Developer ID certificate
      if: env.MACOS_CERT_P12_BASE64 != ''
      shell: bash
      run: |
        set -euo pipefail
        KEYCHAIN_PATH="$RUNNER_TEMP/signing.keychain-db"
        KEYCHAIN_PASSWORD="$(openssl rand -base64 24)"
        echo "SIGNING_KEYCHAIN=$KEYCHAIN_PATH" >> "$GITHUB_ENV"
        echo "$MACOS_CERT_P12_BASE64" | base64 --decode > "$RUNNER_TEMP/cert.p12"
        security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
        security set-keychain-settings -lut 21600 "$KEYCHAIN_PATH"
        security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
        security import "$RUNNER_TEMP/cert.p12" -k "$KEYCHAIN_PATH" -P "$MACOS_CERT_PASSWORD" -T /usr/bin/codesign -T /usr/bin/security
        rm -f "$RUNNER_TEMP/cert.p12"
        security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
        curl -fsSLo "$RUNNER_TEMP/DeveloperIDG2CA.cer" https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer
        security import "$RUNNER_TEMP/DeveloperIDG2CA.cer" -k "$KEYCHAIN_PATH" || true
        rm -f "$RUNNER_TEMP/DeveloperIDG2CA.cer"
        security list-keychains -d user -s "$KEYCHAIN_PATH" $(security list-keychains -d user | sed 's/"//g')
        IDENTITY="$(security find-identity -v -p codesigning "$KEYCHAIN_PATH" | grep -o '"Developer ID Application:[^"]*"' | head -1 | tr -d '"' || true)"
        if [[ -z "$IDENTITY" ]]; then
          echo "::error::MACOS_CERT_P12_BASE64 is set but no valid Developer ID Application identity was found"
          exit 1
        fi
        echo "CODESIGN_IDENTITY=$IDENTITY" >> "$GITHUB_ENV"
    - name: Build, sign, notarize and staple the app and the DMG
      if: env.MACOS_CERT_P12_BASE64 != ''
      shell: bash
      run: |
        set -euo pipefail
        if [[ -z "$APPLE_ID" || -z "$APPLE_APP_PASSWORD" || -z "$APPLE_TEAM_ID" ]]; then
          echo "::error::APPLE_ID, APPLE_APP_PASSWORD and APPLE_TEAM_ID are required for notarization"
          exit 1
        fi
        OUT="$RUNNER_TEMP/app"
        OUT2="$RUNNER_TEMP/signed"
        A="$OUT/Fotella.app"
        bash packaging/macos/build-app.sh --root "$GITHUB_WORKSPACE" --out "$OUT" --signed
        codesign --force --sign "$CODESIGN_IDENTITY" --timestamp --options runtime "$A/Contents/MacOS/fotella-raw-worker"
        codesign --force --sign "$CODESIGN_IDENTITY" --timestamp --options runtime "$A/Contents/MacOS/fotella"
        codesign --force --sign "$CODESIGN_IDENTITY" --timestamp --options runtime "$A"
        codesign --verify --strict --verbose=2 "$A"
        ditto -c -k --keepParent "$A" "$RUNNER_TEMP/Fotella.zip"
        xcrun notarytool submit "$RUNNER_TEMP/Fotella.zip" --apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
        rm -f "$RUNNER_TEMP/Fotella.zip"
        xcrun stapler staple "$A"
        xcrun stapler validate "$A"
        bash packaging/macos/build-dmg.sh --root "$GITHUB_WORKSPACE" --out "$OUT2" --app-dir "$A" --signed
        DMG="$(ls "$OUT2"/*.dmg)"
        codesign --sign "$CODESIGN_IDENTITY" --timestamp "$DMG"
        xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
        xcrun stapler staple "$DMG"
        xcrun stapler validate "$DMG"
        spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
    - name: Upload the signed DMG and updater archive
      if: env.MACOS_CERT_P12_BASE64 != ''
      uses: actions/upload-artifact@v4
      with:
        name: fotella-macos-dmg
        path: |
          ${{ runner.temp }}/signed/*.dmg
          ${{ runner.temp }}/signed/*.app.tar.gz
        if-no-files-found: error
    - name: Clean up the signing keychain
      if: always() && env.MACOS_CERT_P12_BASE64 != ''
      shell: bash
      run: |
        if [[ -n "${SIGNING_KEYCHAIN:-}" && -f "${SIGNING_KEYCHAIN}" ]]; then
          security delete-keychain "${SIGNING_KEYCHAIN}" || true
        fi
YAML

# The approved windows-msi job, compared exactly against the workflow.
EXPECTED_WINDOWS_MSI = Psych.safe_load(<<~'YAML', aliases: false).freeze
  # Added 2026-11-22 under the in-app updater brief (relayed Josh pre-approval, to confirm in PR review): build the per-user MSI on a GitHub-hosted runner.
  # scripts/build-app.sh refuses RUSTFLAGS on Windows, so the toolchain comes from
  # rust-toolchain.toml through rustup, not from a setup action that sets RUSTFLAGS.
  runs-on: windows-latest
  timeout-minutes: 120
  steps:
    - name: Checkout
      uses: actions/checkout@v4
    - name: Install the Rust toolchain from rust-toolchain.toml
      shell: bash
      run: |
        rustup toolchain install
        rustc --version
        cargo --version
    - name: Install WiX 5.0.2
      shell: pwsh
      run: |
        dotnet tool install --global wix --version 5.0.2
        wix --version
    - name: Build the release binaries
      shell: bash
      run: bash scripts/build-app.sh --release
    - name: Build the MSI
      shell: pwsh
      run: powershell -ExecutionPolicy Bypass -File packaging\windows\build-msi.ps1 -RepoRoot "$env:GITHUB_WORKSPACE" -OutDir "$env:RUNNER_TEMP\msi" -SkipBuild
    - name: Upload the MSI
      uses: actions/upload-artifact@v4
      with:
        name: fotella-windows-msi
        path: ${{ runner.temp }}/msi/*.msi
        if-no-files-found: error
YAML

# The approved linux-appimage job, compared exactly against the workflow.
EXPECTED_LINUX_APPIMAGE = Psych.safe_load(<<~'YAML', aliases: false).freeze
  # Added 2026-11-22 under the in-app updater brief (relayed Josh pre-approval, to confirm in PR review): build the AppImage on a GitHub-hosted runner.
  # Ubuntu 22.04 ships glibc 2.35, the floor build-appimage.sh enforces.
  # appimagetool is the continuous build the rights record pins by SHA-256.
  runs-on: ubuntu-22.04
  timeout-minutes: 120
  steps:
    - name: Checkout
      uses: actions/checkout@v4
    - name: Install the Rust toolchain from rust-toolchain.toml
      shell: bash
      run: |
        rustup toolchain install
        rustc --version
        cargo --version
    - name: Install the pinned appimagetool
      shell: bash
      run: |
        set -euo pipefail
        mkdir -p "$RUNNER_TEMP/bin"
        curl -fsSLo "$RUNNER_TEMP/bin/appimagetool.AppImage" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
        echo "e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03  $RUNNER_TEMP/bin/appimagetool.AppImage" | sha256sum -c -
        chmod +x "$RUNNER_TEMP/bin/appimagetool.AppImage"
        printf '#!/bin/sh\nAPPIMAGE_EXTRACT_AND_RUN=1 exec "%s" "$@"\n' "$RUNNER_TEMP/bin/appimagetool.AppImage" > "$RUNNER_TEMP/bin/appimagetool"
        chmod +x "$RUNNER_TEMP/bin/appimagetool"
        echo "$RUNNER_TEMP/bin" >> "$GITHUB_PATH"
    - name: Build the AppImage
      shell: bash
      run: bash packaging/linux/build-appimage.sh --root "$GITHUB_WORKSPACE" --out "$RUNNER_TEMP/appimage"
    - name: Upload the AppImage
      uses: actions/upload-artifact@v4
      with:
        name: fotella-linux-appimage
        path: ${{ runner.temp }}/appimage/*.AppImage
        if-no-files-found: error
YAML

# The approved update-feed job, compared exactly against the workflow.
EXPECTED_UPDATE_FEED = Psych.safe_load(<<~'YAML', aliases: false).freeze
  # Added 2026-11-22 under the in-app updater brief (relayed Josh pre-approval, to confirm in PR review): sign the update feed in CI. UPDATE_SIGNING_KEY holds a
  # whole unencrypted minisign .key file. Only the signing step sees it; it is written
  # with umask 077 and deleted even when the step fails. The job uploads every asset,
  # the .minisig files, latest.json and latest.json.minisig as one workflow artifact.
  # It publishes nothing.
  needs: [macos-dmg, windows-msi, linux-appimage]
  runs-on: ubuntu-latest
  timeout-minutes: 60
  steps:
    - name: Checkout
      uses: actions/checkout@v4
    - name: Install the Rust toolchain from rust-toolchain.toml
      shell: bash
      run: |
        rustup toolchain install
        rustc --version
        cargo --version
    - name: Download the built assets
      uses: actions/download-artifact@v4
      with:
        path: ${{ runner.temp }}/assets
        merge-multiple: true
    - name: Check that every updater asset exists
      shell: bash
      run: |
        set -euo pipefail
        . packaging/bundle-identity.env
        ls -l "$RUNNER_TEMP/assets"
        for f in "$FOTELLA_ARTIFACT_BASE-macos-arm64.dmg" "$FOTELLA_ARTIFACT_BASE-macos-arm64.app.tar.gz" "$FOTELLA_ARTIFACT_BASE-windows-x86_64.msi" "$FOTELLA_ARTIFACT_BASE-linux-x86_64.AppImage"; do
          if [[ ! -f "$RUNNER_TEMP/assets/$f" ]]; then
            echo "::error::missing release asset $f (the macOS updater archive needs the signed macos-dmg path)"
            exit 1
          fi
        done
    - name: Sign the update feed
      shell: bash
      env:
        UPDATE_SIGNING_KEY: ${{ secrets.UPDATE_SIGNING_KEY }}
      run: |
        set -euo pipefail
        if [[ -z "$UPDATE_SIGNING_KEY" ]]; then
          echo "::error::UPDATE_SIGNING_KEY is not set"
          exit 1
        fi
        . packaging/bundle-identity.env
        KEY="$RUNNER_TEMP/update-signing.key"
        trap 'rm -f "$KEY"' EXIT
        (umask 077 && printf '%s\n' "$UPDATE_SIGNING_KEY" > "$KEY")
        NOTES="packaging/release/notes/v$FOTELLA_VERSION.md"
        if [[ ! -f "$NOTES" ]]; then
          echo "::warning::$NOTES not found; the feed notes say only the version"
          NOTES="$RUNNER_TEMP/notes.md"
          printf 'Fotella %s\n' "$FOTELLA_VERSION" > "$NOTES"
        fi
        bash packaging/release/make-update-feed.sh "$RUNNER_TEMP/assets" "$FOTELLA_VERSION" "$NOTES" "$KEY" "$RUNNER_TEMP/feed"
        test -f "$RUNNER_TEMP/feed/latest.json"
        test -f "$RUNNER_TEMP/feed/latest.json.minisig"
        test "$(ls "$RUNNER_TEMP/feed"/*.minisig | wc -l)" -eq 4
        cp "$RUNNER_TEMP/assets"/* "$RUNNER_TEMP/feed/"
        ls -l "$RUNNER_TEMP/feed"
    - name: Remove the signing key file
      if: always()
      shell: bash
      run: rm -f "$RUNNER_TEMP/update-signing.key"
    - name: Upload the release assets and the signed feed
      uses: actions/upload-artifact@v4
      with:
        name: fotella-release
        path: ${{ runner.temp }}/feed/*
        if-no-files-found: error
YAML

# Every approved build job and its exact definition.
APPROVED_JOBS = {
  "macos-dmg" => EXPECTED_MACOS_DMG,
  "windows-msi" => EXPECTED_WINDOWS_MSI,
  "linux-appimage" => EXPECTED_LINUX_APPIMAGE,
  "update-feed" => EXPECTED_UPDATE_FEED
}.freeze

def fail_contract(message)
  warn "release-workflow-guard: FAIL: #{message}"
  exit 1
end

def require_hash(value, path)
  raise ContractError, "#{path} must be a mapping" unless value.is_a?(Hash)

  value
end

def require_exact_keys(value, expected, path)
  actual = value.keys.map(&:to_s).sort
  wanted = expected.sort
  return if actual == wanted

  raise ContractError, "#{path} keys must be #{wanted.join(', ')} and were #{actual.join(', ')}"
end

def validate_dispatch(value)
  dispatch = require_hash(value, "on")
  require_exact_keys(dispatch, ["workflow_dispatch"], "on")
  workflow_dispatch = require_hash(dispatch["workflow_dispatch"], "on.workflow_dispatch")
  require_exact_keys(workflow_dispatch, ["inputs"], "on.workflow_dispatch")
  inputs = require_hash(workflow_dispatch["inputs"], "on.workflow_dispatch.inputs")
  require_exact_keys(inputs, ["note"], "on.workflow_dispatch.inputs")
  note = require_hash(inputs["note"], "on.workflow_dispatch.inputs.note")
  require_exact_keys(note, ["default", "description", "required"], "on.workflow_dispatch.inputs.note")
  raise ContractError, "note.required must be false" unless note["required"] == false
end

def validate_permissions(value)
  permissions = require_hash(value, "permissions")
  require_exact_keys(permissions, ["contents"], "permissions")
  raise ContractError, "permissions.contents must be read" unless permissions["contents"] == "read"
end

def validate_jobs(value)
  jobs = require_hash(value, "jobs")
  job_keys = jobs.keys.map(&:to_s).sort
  allowed = [
    ["contract-guard"],
    ["contract-guard", "macos-dmg"],
    APPROVED_JOBS.keys.unshift("contract-guard").sort
  ]
  unless allowed.include?(job_keys)
    raise ContractError, "jobs keys must be one of #{allowed.map { |k| k.join(', ') }.join(' | ')} and were #{job_keys.join(', ')}"
  end
  job = require_hash(jobs["contract-guard"], "jobs.contract-guard")
  require_exact_keys(job, ["runs-on", "steps", "timeout-minutes"], "jobs.contract-guard")
  raise ContractError, "contract-guard must run on ubuntu-latest" unless job["runs-on"] == "ubuntu-latest"
  raise ContractError, "contract-guard timeout must be 5 minutes" unless job["timeout-minutes"] == 5

  steps = job["steps"]
  raise ContractError, "contract-guard.steps must be a sequence" unless steps.is_a?(Array)
  raise ContractError, "contract-guard must have exactly two steps" unless steps.length == 2

  checkout = require_hash(steps[0], "jobs.contract-guard.steps[0]")
  require_exact_keys(checkout, ["name", "uses"], "jobs.contract-guard.steps[0]")
  raise ContractError, "the first step must check out the repository" unless checkout == {
    "name" => "Checkout",
    "uses" => "actions/checkout@v4"
  }

  guard = require_hash(steps[1], "jobs.contract-guard.steps[1]")
  require_exact_keys(guard, ["name", "run", "shell"], "jobs.contract-guard.steps[1]")
  expected_guard = {
    "name" => "Validate the release workflow contract",
    "shell" => "bash",
    "run" => 'ruby .github/scripts/release-workflow-guard.rb "$GITHUB_WORKSPACE/.github/workflows/release.yml"'
  }
  raise ContractError, "the second step must run the release workflow guard" unless guard == expected_guard

  APPROVED_JOBS.each do |name, expected|
    next unless jobs.key?(name)

    raise ContractError, "#{name} must match the approved definition" unless jobs[name] == expected
  end
end

path = ARGV.fetch(0) do
  fail_contract("usage: release-workflow-guard.rb WORKFLOW")
end

if ENV["GITHUB_ACTIONS"] == "true"
  puts "GITHUB_WORKFLOW_REF=#{ENV.fetch('GITHUB_WORKFLOW_REF', 'unset')}"
end

begin
  source = File.read(path)
rescue SystemCallError => error
  fail_contract("cannot read #{path}: #{error.message}")
end

begin
  workflow = Psych.safe_load(source, aliases: false)
rescue Psych::Exception => error
  fail_contract("cannot parse #{path}: #{error.message}")
end

begin
  workflow = require_hash(workflow, "workflow")
  if workflow.key?(true) && !workflow.key?("on")
    workflow["on"] = workflow.delete(true)
  end
  require_exact_keys(workflow, ["name", "on", "permissions", "jobs"], "workflow")
  raise ContractError, "workflow name must be release" unless workflow["name"] == "release"
  validate_dispatch(workflow["on"])
  validate_permissions(workflow["permissions"])
  validate_jobs(workflow["jobs"])
rescue ContractError => error
  fail_contract(error.message)
end

puts "Every release job matches its approved definition."
puts "release-workflow-guard: PASS"

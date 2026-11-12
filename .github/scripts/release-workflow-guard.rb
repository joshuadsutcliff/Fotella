#!/usr/bin/env ruby

require "psych"

class ContractError < StandardError
end

EXPECTED_MACOS_DMG = {
  "runs-on" => "macos-latest",
  "timeout-minutes" => 120,
  "steps" => [
    { "name" => "Checkout", "uses" => "actions/checkout@v4" },
    {
      "name" => "Install the Rust toolchain from rust-toolchain.toml",
      "shell" => "bash",
      "run" => "rustup toolchain install\nrustc --version\ncargo --version\n"
    },
    {
      "name" => "Build the DMG",
      "shell" => "bash",
      "run" => 'bash packaging/macos/build-dmg.sh --root "$GITHUB_WORKSPACE" --out "$RUNNER_TEMP"'
    },
    {
      "name" => "Upload the DMG",
      "uses" => "actions/upload-artifact@v4",
      "with" => {
        "name" => "fotella-macos-dmg",
        "path" => '${{ runner.temp }}/*.dmg',
        "if-no-files-found" => "error"
      }
    }
  ]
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
  unless job_keys == ["contract-guard"] || job_keys == ["contract-guard", "macos-dmg"]
    raise ContractError, "jobs keys must be contract-guard or contract-guard, macos-dmg and were #{job_keys.join(', ')}"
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

  if jobs.key?("macos-dmg")
    raise ContractError, "macos-dmg must match the approved definition" unless jobs["macos-dmg"] == EXPECTED_MACOS_DMG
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

puts "Fotella release artifacts build on the LAN hosts."
puts "release-workflow-guard: PASS"

#!/usr/bin/env bash
# Source in the browser installation step. Playwright starts its own sudo
# shell, so a caller's APT_CONFIG would not reach both apt-get invocations.
set -euo pipefail

if [[ ${GITHUB_ACTIONS:-} != true || ${RUNNER_ENVIRONMENT:-} != github-hosted ||
      ${RUNNER_OS:-} != Linux ]] || ! grep -qx 'VERSION_CODENAME=noble' /etc/os-release; then
  echo 'Browser dependency setup requires a hosted Ubuntu 24.04 runner.' >&2
  exit 1
fi
test -s /etc/apt/sources.list.d/ubuntu.sources

# Override only the leaf options. Moving a Binary::apt-get subtree into
# the root also replaces the Dir prefix, making /var/lib/apt relative.
browser_apt_conf=$(sudo mktemp /etc/apt/apt.conf.d/99oodhive-browser-XXXXXXXX)
readonly browser_apt_conf
trap 'sudo rm -- "$browser_apt_conf"' EXIT
sudo tee "$browser_apt_conf" >/dev/null <<'EOF'
Dir::Etc::sourcelist "/etc/apt/sources.list.d/ubuntu.sources";
Dir::Etc::sourceparts "-";
APT::Update::Error-Mode "any";
EOF

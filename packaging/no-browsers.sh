#!/usr/bin/env bash
# Takes the browsers and drivers off a GitHub runner, so that Spul has to get
# its own. RUNNER_OS says which system it is.
set -euo pipefail

case "$RUNNER_OS" in
  Linux)
    sudo rm -rf /opt/google/chrome /usr/bin/google-chrome* /usr/bin/chromium* /usr/bin/chromedriver /usr/bin/firefox /usr/bin/geckodriver /usr/local/bin/chrome* /usr/local/bin/geckodriver /usr/local/share/chrom* ;;
  macOS)
    sudo rm -rf /Applications/*Chrome*.app /Applications/Firefox.app
    sudo rm -f {"$(brew --prefix)",/usr/local}/bin/{chromedriver,geckodriver} ;;
  Windows)
    folders=("/c/Program Files/Google/Chrome" "/c/Program Files/Mozilla Firefox" /c/SeleniumWebDrivers)
    # A folder that some program still works in cannot go, but what is in it can.
    rm -rf "${folders[@]}" || true
    for folder in "${folders[@]}"; do
      if [ -d "$folder" ] && [ -n "$(find "$folder" -type f)" ]; then echo "$folder still has files"; exit 1; fi
    done ;;
esac
for name in google-chrome chrome chromedriver; do
  if command -v "$name"; then echo "$name is still here"; exit 1; fi
done

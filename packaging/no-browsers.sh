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
    rm -rf "/c/Program Files/Google/Chrome" "/c/Program Files/Mozilla Firefox" /c/SeleniumWebDrivers ;;
esac
for name in google-chrome chrome chromedriver; do
  if command -v "$name"; then echo "$name is still here"; exit 1; fi
done

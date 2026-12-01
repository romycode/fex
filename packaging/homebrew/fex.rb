# Homebrew Cask template for the macOS package built by scripts/package.sh
# (dist/Fex-macos-arm64.zip, which contains Fex.app).
#
# To use it, copy it to a tap as Casks/fex.rb.
cask "fex" do
  version "0.2.0-beta.1"
  # Placeholder: replace :no_check with the real checksum of the release zip
  # when publishing (shasum -a 256 dist/Fex-macos-arm64.zip).
  sha256 :no_check

  url "https://github.com/romycode/fex/releases/download/v#{version}/Fex-macos-arm64.zip"
  name "Fex"
  desc "File manager built with GPUI"
  homepage "https://github.com/romycode/fex"

  depends_on arch: :arm64
  depends_on macos: ">= :monterey"

  app "Fex.app"

  zap trash: "~/Library/Application Support/fex"

  caveats <<~EOS
    Fex is not signed with a Developer ID or notarized yet, so macOS
    Gatekeeper will block it on first launch. To allow it, remove the
    quarantine attribute:

      xattr -dr com.apple.quarantine "#{appdir}/Fex.app"
  EOS
end

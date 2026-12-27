# Homebrew formula for HandTrue.
#
# Template for the aryanghai12/homebrew-tap formula. The version and sha256
# values below are placeholders, filled in from the release checksums when the
# tap is updated; publishing the tap is not yet automated, so this file is not
# an installable formula as it stands.
#
#   brew install aryanghai12/tap/handtrue
class Handtrue < Formula
  desc "Local-first session continuity for Claude Code"
  homepage "https://github.com/aryanghai12/HandTrue"
  version "0.3.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/aryanghai12/handtrue/releases/download/v#{version}/handtrue-aarch64-apple-darwin.tar.gz"
      sha256 "{{SHA256_DARWIN_ARM64}}"
    end
    on_intel do
      url "https://github.com/aryanghai12/handtrue/releases/download/v#{version}/handtrue-x86_64-apple-darwin.tar.gz"
      sha256 "{{SHA256_DARWIN_X64}}"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/aryanghai12/handtrue/releases/download/v#{version}/handtrue-aarch64-unknown-linux-musl.tar.gz"
      sha256 "{{SHA256_LINUX_ARM64}}"
    end
    on_intel do
      url "https://github.com/aryanghai12/handtrue/releases/download/v#{version}/handtrue-x86_64-unknown-linux-musl.tar.gz"
      sha256 "{{SHA256_LINUX_X64}}"
    end
  end

  def install
    bin.install "handtrue"
  end

  def caveats
    <<~EOS
      Register HandTrue's hooks with Claude Code:
        handtrue enable

      HandTrue edits only your user-level Claude Code settings, keeps a backup in
      ~/.handtrue/backups, and `handtrue disable` restores it byte for byte.
    EOS
  end

  test do
    assert_match "handtrue", shell_output("#{bin}/handtrue --version")
    assert_match "Enabled", shell_output("#{bin}/handtrue status", 1)
  end
end

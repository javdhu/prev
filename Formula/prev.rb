# Homebrew formula for javdhu/homebrew-tap (copy to Formula/prev.rb in your tap repo
# and replace the SHA256 placeholders after cutting the v0.1.0 GitHub Release).
class Prev < Formula
  desc "Side-by-side terminal Preview for coding agents and humans"
  homepage "https://github.com/javdhu/prev"
  version "0.1.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_MACOS_ARM64_SHA256"
    else
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_MACOS_X86_64_SHA256"
    end
  end

  on_linux do
    depends_on "sqlite"
    depends_on "zlib"

    if Hardware::CPU.arm?
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_LINUX_ARM64_SHA256"
    else
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_LINUX_X86_64_SHA256"
    end
  end

  def install
    bin.install "prev"
  end

  def caveats
    s = <<~EOS
      To teach Claude Code, Codex, OpenCode, or Gemini CLI when to open prev:
        npx skills add javdhu/prev
    EOS
    if OS.linux?
      s += <<~EOS

        On Linux, install optional runtime tools for raster images and PDFs:
          ffmpeg (images) and poppler / poppler-utils (PDF rendering & search)
      EOS
    end
    s
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/prev --version")
  end
end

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
      sha256 "83183830aaed6297a2c18c8d50488349f4ff005dafaf0d1f1241426a427204c3"
    else
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-x86_64-apple-darwin.tar.gz"
      sha256 "3af35f3af9e11c5817a218329cdfba42f5c42a7b06cb4f5a7e409a47fdbd2ac1"
    end
  end

  on_linux do
    depends_on "sqlite"
    depends_on "zlib"

    if Hardware::CPU.arm?
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "48c4be4d120f5e439e0f5da061c214cfcfb81c7f415c50f924a36d6b714ca288"
    else
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "4ad96e034c059f0c3e44d4a22596044764ef6a8b5a9df1a43d3157a448398023"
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

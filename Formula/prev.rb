# Homebrew formula for javdhu/homebrew-tap
class Prev < Formula
  desc "Side-by-side terminal Preview for coding agents and humans"
  homepage "https://github.com/javdhu/prev"
  version "0.1.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-aarch64-apple-darwin.tar.gz"
      sha256 "3bed4ddc7d70e377fc9e52ecc12fcf932029264a956bc5da6692e1cf2f739f0e"
    else
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-x86_64-apple-darwin.tar.gz"
      sha256 "beba2667e78b9ce60fa5c64b3e75f1f8d87b1818e81ebfd757b635be109359ac"
    end
  end

  on_linux do
    depends_on "sqlite"
    depends_on "zlib"

    if Hardware::CPU.arm?
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "1a56a511850b7bd71f31b693c403248c216239e3008b122a5adbe7307dc668ea"
    else
      url "https://github.com/javdhu/prev/releases/download/v#{version}/prev-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "5cf1d121c8d0a8590e6c42128405709015204a475e8f0302132c943b13c70730"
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

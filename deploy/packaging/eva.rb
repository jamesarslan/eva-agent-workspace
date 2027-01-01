# The Eva release includes a copy of this formula with the published archive checksums.

class Eva < Formula
  desc "Coding agent for the terminal and browser with local or cloud models"
  homepage "https://jamesarslan.github.io/eva-agent-workspace/"
  version "0.31.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/jamesarslan/eva-agent-workspace/releases/download/v#{version}/eva-#{version}-macos-aarch64.tar.gz"
      sha256 "REPLACE_WITH_MACOS_AARCH64_SHA256"
    else
      url "https://github.com/jamesarslan/eva-agent-workspace/releases/download/v#{version}/eva-#{version}-macos-x86_64.tar.gz"
      sha256 "REPLACE_WITH_MACOS_X86_64_SHA256"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/jamesarslan/eva-agent-workspace/releases/download/v#{version}/eva-#{version}-linux-aarch64.tar.gz"
      sha256 "REPLACE_WITH_LINUX_AARCH64_SHA256"
    else
      url "https://github.com/jamesarslan/eva-agent-workspace/releases/download/v#{version}/eva-#{version}-linux-x86_64.tar.gz"
      sha256 "REPLACE_WITH_LINUX_X86_64_SHA256"
    end
  end

  def install
    bin.install "bin/eva"
    bin.install "bin/eva-d"
    bin.install "bin/wb"
    bin.install "bin/eva-evals"
    bin.install "bin/eva-ears" if OS.mac?
  end

  def post_install
    (var/"eva").mkpath
  end

  service do
    run [opt_bin/"eva-d"]
    keep_alive true
    working_dir var/"eva"
    log_path var/"log/eva-d.log"
    error_log_path var/"log/eva-d.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/eva --version")
  end
end

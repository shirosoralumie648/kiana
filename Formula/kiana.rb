class Kiana < Formula
  desc "Kiana terminal coding agent CLI"
  homepage "https://github.com/shirosoralumie648/kiana"
  version "0.1.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/shirosoralumie648/kiana/releases/download/v0.1.0/kiana-v0.1.0-macos-aarch64.tar.gz"
      sha256 "504336ae2c2959de04ac134754b4835890b559fe3ed3f4c9f94d8a8cc207e0ca"
    elsif Hardware::CPU.intel?
      url "https://github.com/shirosoralumie648/kiana/releases/download/v0.1.0/kiana-v0.1.0-macos-x86_64.tar.gz"
      sha256 "38b285998cdde3bd14348bea6bb4fcdb349c5e9e63ce6cf5d51f66ea998d1a77"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/shirosoralumie648/kiana/releases/download/v0.1.0/kiana-v0.1.0-linux-x86_64.tar.gz"
      sha256 "e48cc5b88d075c8ce2ab4739adb3f6e13b9983f10a115e9be5e198b8ff40cd62"
    end
  end

  def install
    odie "Kiana supports macOS arm64/x86_64 and Linux x86_64 only" unless (OS.mac? && (Hardware::CPU.arm? || Hardware::CPU.intel?)) || (OS.linux? && Hardware::CPU.intel?)
    bin.install "kiana", "kiana-rpc", "kiana-host"
  end

  test do
    assert_equal version.to_s, shell_output("#{bin}/kiana --version").strip
    assert_path_exists bin/"kiana-rpc"
    assert_path_exists bin/"kiana-host"
  end
end

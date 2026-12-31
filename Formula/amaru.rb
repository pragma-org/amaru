class Amaru < Formula
  desc "A Cardano blockchain node implementation"
  homepage "https://github.com/pragma-org/amaru"
  version "10.11.20261224"
  license "Apache-2.0"

  on_macos do
    depends_on arch: :arm64

    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261224/amaru-10.11.20261224-macos-aarch64.tar.gz"
      sha256 "bce8d6a84249309ff5960bb4122221fa61656f9994d2e0409c31b3a4fcef2306"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261224/amaru-10.11.20261224-linux-aarch64.tar.gz"
      sha256 "d8f86f5e75843f55f82dc0cb46ec97eb65d5e169d306dcba0a1cb0c89332e188"
    end

    on_intel do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261224/amaru-10.11.20261224-linux-x86_64.tar.gz"
      sha256 "3cd9faebea53d6efe2f9253f764eda1376667d7330b512a7779221661cc14a84"
    end
  end

  def install
    root = if File.exist?("bin/amaru")
      Pathname.pwd
    else
      candidate = Dir["*/bin/amaru"].find { |entry| File.file?(entry) }
      candidate.nil? ? nil : Pathname.new(candidate).dirname.dirname
    end

    odie "expected extracted Amaru archive contents" if root.nil?

    bin.install root/"bin/amaru"
    man1.install root/"share/man/man1/amaru.1"
    bash_completion.install root/"share/bash-completion/completions/amaru"
    zsh_completion.install root/"share/zsh/site-functions/_amaru"
    fish_completion.install root/"share/fish/vendor_completions.d/amaru.fish"

    docs = root/"share/doc/amaru"
    if docs.directory?
      Dir[docs/"*"].sort.each do |path|
        pkgshare.install path
      end
    end
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/amaru --version")
  end
end

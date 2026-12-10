class Amaru < Formula
  desc "A Cardano blockchain node implementation"
  homepage "https://github.com/pragma-org/amaru"
  version "10.11.20261210"
  license "Apache-2.0"

  on_macos do
    depends_on arch: :arm64

    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261210/amaru-10.11.20261210-macos-aarch64.tar.gz"
      sha256 "382408aec281a63e05572c8142434ffe926a76c72b74eeceb83b83db912cffcc"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261210/amaru-10.11.20261210-linux-aarch64.tar.gz"
      sha256 "12a92530251f71adf3769e80e2bd6fe32f5af777daf0976b0006dee169319ecf"
    end

    on_intel do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261210/amaru-10.11.20261210-linux-x86_64.tar.gz"
      sha256 "578718bbb7677f2c33c61981c61095b4b6d7f05486a4702541c32bc8787c5c61"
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

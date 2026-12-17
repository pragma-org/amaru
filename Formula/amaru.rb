class Amaru < Formula
  desc "A Cardano blockchain node implementation"
  homepage "https://github.com/pragma-org/amaru"
  version "10.11.20261217"
  license "Apache-2.0"

  on_macos do
    depends_on arch: :arm64

    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261217/amaru-10.11.20261217-macos-aarch64.tar.gz"
      sha256 "b4b354cfb43d010e15eb6b49f92d39172a788224485feaf798c8df98926cc302"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261217/amaru-10.11.20261217-linux-aarch64.tar.gz"
      sha256 "bb40c0d8c7fdb7d04097a96e8a2da568bda02729c6a3e9ba527f2317466619bd"
    end

    on_intel do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261217/amaru-10.11.20261217-linux-x86_64.tar.gz"
      sha256 "f0205736c38f0e47153a0ce9143b04e555da511f1b9b95fe3a0ac8485696daf0"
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

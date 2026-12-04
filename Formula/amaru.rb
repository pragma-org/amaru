class Amaru < Formula
  desc "A Cardano blockchain node implementation"
  homepage "https://github.com/pragma-org/amaru"
  version "10.11.20261204"
  license "Apache-2.0"

  on_macos do
    depends_on arch: :arm64

    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261204/amaru-10.11.20261204-macos-aarch64.tar.gz"
      sha256 "8560c2870a5d40d08aa63f98da433687f900da04da2849885355f8131292a172"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261204/amaru-10.11.20261204-linux-aarch64.tar.gz"
      sha256 "922d90a8d207ecf02f210206331f60452da570d644e01b958c93d3a3224ff199"
    end

    on_intel do
      url "https://github.com/pragma-org/amaru/releases/download/v10.11.20261204/amaru-10.11.20261204-linux-x86_64.tar.gz"
      sha256 "f5e8a4fcd760b8633d66072bf36fdf66094eea35b8c30f3509da1dd40d132847"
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

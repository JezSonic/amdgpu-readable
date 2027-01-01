# COPR "make srpm" source: builds the source tarball from the current commit and an SRPM from it.
# COPR calls:  make -f .copr/Makefile srpm outdir=<dir> spec=<path to spec>
spec   ?= pkg/fedora/amdgpu-readable.spec
outdir ?= .
name    = amdgpu-readable
version = $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

srpm:
	# COPR runs this in a minimal mock chroot that has no git; install it when it is missing.
	command -v git >/dev/null || dnf -y install git
	mkdir -p "$(outdir)"
	git archive --format=tar.gz --prefix=$(name)-$(version)/ -o "$(outdir)/$(name)-$(version).tar.gz" HEAD
	rpmbuild -bs "$(spec)" \
		--define "_sourcedir $(outdir)" \
		--define "_srcrpmdir $(outdir)" \
		--define "pkg_version $(version)"

.PHONY: srpm

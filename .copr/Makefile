.PHONY: srpm
srpm:
	dnf -y install git-core cargo python3 rpm-build tar gzip ca-certificates
	python3 packaging/stores/source.py build-srpm
	version=$$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])'); \
	  sed "s/@VERSION@/$$version/g" packaging/stores/copr.spec.in > build-srpm/rustle.spec
	rpmbuild -bs --define "_sourcedir $(CURDIR)/build-srpm" --define "_srcrpmdir $(outdir)" build-srpm/rustle.spec

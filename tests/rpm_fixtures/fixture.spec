Name: cratezip-fixture
Version: 1.0
Release: 1
Summary: Synthetic archive fixture
License: MIT
BuildArch: noarch
%description
Synthetic archive fixture for read-only package testing.
%install
mkdir -p %{buildroot}/usr/share/cratezip-fixture
printf 'Independent RPM fixture\n' > %{buildroot}/usr/share/cratezip-fixture/hello.txt
%files
/usr/share/cratezip-fixture/hello.txt

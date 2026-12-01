{
  description = "Fast, portable terminal UI for browsing databases";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        workspace = (pkgs.lib.importTOML ./Cargo.toml).workspace.package;
        tablecli = pkgs.rustPlatform.buildRustPackage {
          pname = "tablecli";
          inherit (workspace) version;
          src = pkgs.lib.cleanSource ./.;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [
            "--package"
            "tablecli"
          ];
          # A C/C++ compiler (stdenv) builds the bundled DuckDB; on macOS
          # stdenv also brings the SDK (Security framework for the
          # Keychain). nixpkgs' cargo setup hook tells crates that wrap a C
          # library to use the system's instead of building their own
          # (`LIBSQLITE3_SYS_USE_PKG_CONFIG=1`, `AWS_LC_SYS_USE_SYSTEM=1`),
          # so SQLite and AWS-LC (the TLS crypto library) are provided
          # here and found through pkg-config.
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [
            pkgs.sqlite
            pkgs.aws-lc
          ];
          #
          # The test suite runs in CI (`cargo test`); here it would build
          # everything a second time in the test profile.
          doCheck = false;
          meta = {
            description = "Fast, portable terminal UI for browsing databases";
            homepage = "https://github.com/tablecli/tablecli";
            license = with pkgs.lib.licenses; [
              mit
              asl20
            ];
            mainProgram = "tablecli";
            platforms = pkgs.lib.platforms.unix;
          };
        };
      in
      {
        packages = {
          default = tablecli;
          inherit tablecli;
        };

        apps.default = flake-utils.lib.mkApp { drv = tablecli; };

        # `nix develop`: the toolchain used by contributors and CI.
        devShells.default = pkgs.mkShell {
          inputsFrom = [ tablecli ];
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            rust-analyzer
          ];
        };

        formatter = pkgs.nixfmt-rfc-style;
      }
    );
}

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
          # Drivers are pure Rust or bundled C/C++ (SQLite, DuckDB, ring), so
          # a C/C++ compiler (stdenv) is enough; on macOS stdenv also brings
          # the SDK (Security framework for the Keychain). In the Nix build
          # libsqlite3-sys links SQLite dynamically (the first CI run failed
          # with `cannot find -lsqlite3`), so provide it.
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.sqlite ];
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

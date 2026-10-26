{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  inputs.flake-parts.url = "github:hercules-ci/flake-parts";
  inputs.flake-parts.inputs.nixpkgs-lib.follows = "nixpkgs";
  inputs.crane.url = "github:ipetkov/crane";
  inputs.treefmt-nix.url = "github:numtide/treefmt-nix";
  inputs.treefmt-nix.inputs.nixpkgs.follows = "nixpkgs";

  outputs = inputs @ {
    flake-parts,
    crane,
    treefmt-nix,
    ...
  }:
    flake-parts.lib.mkFlake {inherit inputs;} {
      imports = [
        treefmt-nix.flakeModule
      ];
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      perSystem = {
        self',
        pkgs,
        lib,
        config,
        ...
      }: let
        craneLib = crane.mkLib pkgs;

        # Only what cargo needs, so that edits elsewhere do not cause rebuilds.
        # The tests read programs from testing/, the parser its grammar from
        # emulator-2a-lib/syntax/.
        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./emulator-2a
            ./emulator-2a-lib
            ./testing
          ];
        };

        commonArgs = {
          inherit src;
          inherit (craneLib.crateNameFromCargoToml {cargoToml = ./emulator-2a/Cargo.toml;}) pname version;
          strictDeps = true;
        };

        # The release profile uses LTO, so it is only used for the package.
        # Lints and tests use the much faster dev profile.
        releaseArtifacts = craneLib.buildDepsOnly (commonArgs // {doCheck = false;});
        devArgs =
          commonArgs
          // {
            CARGO_PROFILE = "dev";
            cargoExtraArgs = "--locked --all-features";
          };
        devArtifacts = craneLib.buildDepsOnly devArgs;

        # The feature sets differ, so these do not share devArtifacts fully
        testNoDefaultFeatures = crate:
          craneLib.cargoTest (devArgs
            // {
              cargoArtifacts = devArtifacts;
              cargoExtraArgs = "--locked";
              cargoTestExtraArgs = "--no-default-features --manifest-path ${crate}/Cargo.toml";
            });

        emulator = craneLib.buildPackage (commonArgs
          // {
            cargoArtifacts = releaseArtifacts;
            # Tested by checks.test in the dev profile instead
            doCheck = false;
            meta.mainProgram = "2a-emulator";
          });
      in {
        packages."2a-emulator" = emulator;
        packages.default = emulator;
        apps."2a-emulator" = {
          type = "app";
          program = lib.getExe emulator;
          meta.description = "Emulator for the Minirechner 2a";
        };
        apps.default = self'.apps."2a-emulator";

        checks = {
          inherit emulator;
          clippy = craneLib.cargoClippy (devArgs
            // {
              cargoArtifacts = devArtifacts;
              # Like the old CI: report, but do not fail on warnings
              cargoClippyExtraArgs = "--all-targets -- --warn warnings";
            });
          test = craneLib.cargoTest (devArgs // {cargoArtifacts = devArtifacts;});
          test-emulator-no-default-features = testNoDefaultFeatures "emulator-2a";
          test-lib-no-default-features = testNoDefaultFeatures "emulator-2a-lib";
          # README.md is generated from the docs in main.rs
          readme =
            pkgs.runCommand "readme-check" {
              nativeBuildInputs = [pkgs.cargo-readme];
            } ''
              cp -r ${./emulator-2a} emulator-2a
              chmod -R u+w emulator-2a
              cargo-readme readme -r emulator-2a --template ${./README.tpl} --output README.generated.md
              diff -u ${./README.md} README.generated.md || {
                echo "README.md is outdated, regenerate it with:"
                echo "  cargo readme -r emulator-2a --template README.tpl --output README.md"
                exit 1
              }
              touch $out
            '';
        };

        devShells.default = craneLib.devShell {
          inherit (self') checks;
          packages = [
            config.treefmt.build.wrapper
            pkgs.nil
            pkgs.cargo-readme
            pkgs.cargo-workspaces
            pkgs.rust-analyzer
          ];
        };

        treefmt.projectRootFile = "flake.nix";
        # The RAM content has syntax issues
        treefmt.settings.global.excludes = [
          "emulator-2a-lib/src/machine/microprogram_ram_content.rs"
        ];
        treefmt.programs = {
          rustfmt.enable = true;
          # The crates use editions 2018/2021, the 2024 style sorts imports differently
          rustfmt.edition = "2021";
          alejandra.enable = true;
        };
      };
    };
}

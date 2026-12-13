{
  description = "Native egui desktop usage monitor for Claude Code, Codex, Antigravity, GitHub Copilot, Nous Portal, OpenRouter, Runpod, DeepSeek, Anthropic/OpenAI APIs, AWS Cost Explorer, and scriber local harnesses.";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    crane.url = "github:ipetkov/crane";

    devshell.url = "github:numtide/devshell";
    devshell.inputs.nixpkgs.follows = "nixpkgs";

    treefmt-nix.url = "github:numtide/treefmt-nix";
    treefmt-nix.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    inputs:
    let
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      cargoPackage = cargoToml.package;
    in
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [
        inputs.devshell.flakeModule
        inputs.treefmt-nix.flakeModule
      ];

      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      flake.overlays.default =
        final: _prev:
        let
          system = final.stdenv.hostPlatform.system;
        in
        if builtins.hasAttr system inputs.self.packages then
          {
            burnrate = inputs.self.packages.${system}.default;
          }
        else
          { };

      perSystem =
        {
          system,
          lib,
          config,
          ...
        }:
        let
          pkgs = import inputs.nixpkgs {
            localSystem = system;
          };

          license =
            if cargoPackage.license == "MIT" && builtins.pathExists ./LICENSE then
              lib.licenses.mit
            else
              throw "Burnrate flake metadata expects Cargo.toml license = MIT and a root LICENSE file";

          source = lib.cleanSourceWith {
            src = ./.;
            filter =
              path: type:
              let
                name = baseNameOf path;
                rel = lib.removePrefix "${toString ./.}/" (toString path);
              in
              !(
                (
                  type == "directory"
                  && builtins.elem rel [
                    ".direnv"
                    ".git"
                    "target"
                    "website"
                  ]
                )
                || name == "result"
                || lib.hasPrefix "result-" name
              );
          };

          linuxGuiInputs = lib.optionals pkgs.stdenv.isLinux [
            pkgs.fontconfig
            pkgs.libxkbcommon
            pkgs.wayland
            pkgs.vulkan-loader
            pkgs.libGL
            pkgs.xorg.libX11
            pkgs.xorg.libXcursor
            pkgs.xorg.libXi
            pkgs.xorg.libXrandr
            pkgs.dbus
          ];

          linuxCargoTarget =
            {
              x86_64-linux = "X86_64_UNKNOWN_LINUX_GNU";
              aarch64-linux = "AARCH64_UNKNOWN_LINUX_GNU";
            }
            .${system} or null;

          mkScriptApp = name: script: description: {
            type = "app";
            program = "${pkgs.writeShellScriptBin name ''
              exec ${inputs.self}/scripts/${script} "$@"
            ''}/bin/${name}";
            meta.description = description;
          };

          mkCommandApp = name: command: description: {
            type = "app";
            program = "${pkgs.writeShellScriptBin name command}/bin/${name}";
            meta.description = description;
          };
          craneLib = inputs.crane.mkLib pkgs;

          commonArgs = {
            pname = cargoPackage.name;
            inherit (cargoPackage) version;
            src = source;
            strictDeps = true;

            nativeBuildInputs = lib.optionals pkgs.stdenv.isLinux [
              pkgs.pkg-config
              pkgs.makeWrapper
            ];

            buildInputs = linuxGuiInputs;
          }
          // lib.optionalAttrs pkgs.stdenv.isDarwin {
            CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER = "${pkgs.stdenv.cc}/bin/cc";
            CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER = "${pkgs.stdenv.cc}/bin/cc";
          };

          # Cache all 300+ Cargo dependencies as a separate Nix derivation keyed
          # only on Cargo.toml/Cargo.lock so `src/` edits skip dependency rebuilds.
          cargoArtifacts = craneLib.buildDepsOnly commonArgs;
        in
        {
          _module.args.pkgs = pkgs;

          packages = rec {
            burnrate = craneLib.buildPackage (
              commonArgs
              // {
                inherit cargoArtifacts;
                # Full Rust test suites already run in CI `check`, `macos`, and `coverage`.
                doCheck = false;

                postFixup = lib.optionalString pkgs.stdenv.isLinux ''
                  wrapProgram "$out/bin/burnrate" \
                    --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath linuxGuiInputs}"
                '';

                meta = {
                  inherit (cargoPackage) description homepage;
                  changelog = "${cargoPackage.repository}/releases";
                  inherit license;
                  mainProgram = cargoPackage.name;
                  platforms = lib.platforms.linux ++ lib.platforms.darwin;
                };
              }
            );

            default = burnrate;
          };

          apps = {
            burnrate = {
              type = "app";
              program = lib.getExe config.packages.burnrate;
              meta.description = cargoPackage.description;
            };
            default = config.apps.burnrate;
            dev = mkScriptApp "dev" "dev" "Build and run the debug dev version of Burnrate";
            run-release =
              mkScriptApp "run-release" "run-release"
                "Build and run the optimized release version of Burnrate";
            build-app = mkScriptApp "build-app" "build-app" "Build the release Rust/egui binary";
            check = mkScriptApp "check" "check" "Run Rust fmt and clippy";
            test = mkScriptApp "test" "test" "Run Rust unit tests";
            fmt = mkScriptApp "fmt" "fmt" "Format Rust, Nix, and TOML files";
            clean = mkScriptApp "clean" "clean" "Remove build artifacts";
            package-dmg = mkScriptApp "package-dmg" "package-dmg" "Package the macOS .dmg bundle";
            package-crate =
              mkCommandApp "package-crate" "exec cargo package \"$@\""
                "Verify the crates.io package archive";
          };

          devshells.default = {
            name = "${cargoPackage.name}-dev";

            motd = ''
              {202}${cargoPackage.name}{reset} — native egui usage monitor ({bold}${system}{reset})
              $(type menu &>/dev/null && menu)
            '';

            packages = [
              pkgs.cargo
              pkgs.clippy
              pkgs.git
              pkgs.gh
              pkgs.pkg-config
              pkgs.rustc
              pkgs.rustfmt
              pkgs.stdenv.cc
              config.treefmt.build.wrapper
            ]
            ++ linuxGuiInputs;

            env = [
              {
                name = "PATH";
                prefix = "$PWD/scripts";
              }
              {
                name = "RUST_BACKTRACE";
                value = "1";
              }
            ]
            ++ lib.optionals pkgs.stdenv.isDarwin [
              {
                name = "CC";
                value = "/usr/bin/cc";
              }
              {
                name = "CXX";
                value = "/usr/bin/c++";
              }
              {
                name = "CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER";
                value = "/usr/bin/cc";
              }
              {
                name = "CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER";
                value = "/usr/bin/cc";
              }
              {
                name = "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER";
                eval = "$PRJ_ROOT/scripts/dev-codesign-run.sh";
              }
              {
                name = "CARGO_TARGET_X86_64_APPLE_DARWIN_RUNNER";
                eval = "$PRJ_ROOT/scripts/dev-codesign-run.sh";
              }
            ]
            ++ lib.optionals pkgs.stdenv.isLinux [
              {
                name = "CC";
                value = "${pkgs.stdenv.cc}/bin/cc";
              }
              {
                name = "CXX";
                value = "${pkgs.stdenv.cc}/bin/c++";
              }
              {
                name = "CARGO_TARGET_${linuxCargoTarget}_LINKER";
                value = "${pkgs.stdenv.cc}/bin/cc";
              }
              {
                name = "LD_LIBRARY_PATH";
                value = lib.makeLibraryPath linuxGuiInputs;
              }
            ];

            commands = [
              {
                category = "run";
                name = "dev";
                help = "Build and run the debug dev version of Burnrate";
                command = "exec ./scripts/dev \"$@\"";
              }
              {
                category = "run";
                name = "run-release";
                help = "Build and run the optimized release version of Burnrate";
                command = "exec ./scripts/run-release \"$@\"";
              }
              {
                category = "build";
                name = "build-app";
                help = "Build the signed release Rust/egui binary";
                command = "exec ./scripts/build-app \"$@\"";
              }
              {
                category = "build";
                name = "build-pure";
                help = "Build Burnrate through the pure Nix package target";
                command = "exec nix build .#burnrate \"$@\"";
              }
              {
                category = "check";
                name = "check";
                help = "Full local gate: Rust fmt and clippy";
                command = "exec ./scripts/check \"$@\"";
              }
              {
                category = "check";
                name = "test";
                help = "Run Rust unit tests";
                command = "exec ./scripts/test \"$@\"";
              }
              {
                category = "check";
                name = "fmt";
                help = "Format Rust, Nix, and TOML files";
                command = "exec treefmt \"$@\"";
              }
              {
                category = "build";
                name = "clean";
                help = "Remove Rust build artifacts";
                command = "exec ./scripts/clean \"$@\"";
              }
              {
                category = "release";
                name = "package-dmg";
                help = "Package the macOS .dmg bundle (and the .app it wraps)";
                command = "exec ./scripts/package-dmg \"$@\"";
              }
              {
                category = "release";
                name = "package-crate";
                help = "Verify the crates.io package archive";
                command = "cargo package \"$@\"";
              }
              {
                category = "docs";
                name = "docs-dev";
                help = "Start the VitePress dev server for the docs site (hot reload)";
                command = "cd $PRJ_ROOT/website && npm install && npm run dev \"$@\"";
              }
              {
                category = "docs";
                name = "docs-build";
                help = "Build the docs site (static output in website/.vitepress/dist)";
                command = "cd $PRJ_ROOT/website && npm ci && npm run build";
              }
            ];
          };

          treefmt = {
            projectRootFile = "flake.nix";
            programs.nixfmt.enable = true;
            programs.rustfmt.enable = true;
            programs.taplo.enable = true;
            settings.formatter.taplo.excludes = [
              "target/**"
            ];
          };
        };
    };
}

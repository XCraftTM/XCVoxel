//! Tasks for developing and releasing XCVoxel. Run them with `cargo xtask <task>`.

mod licenses;
mod release;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

type TaskResult<T = ()> = Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(bin_name = "cargo xtask", about)]
struct Arguments {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Create the key pair that signs updates. The private key goes into a new file.
    Keygen { private_key_file: PathBuf },
    /// Write the license texts of everything the programs contain into one file.
    Licenses { target: PathBuf },
    /// Pack the programs for Windows into a ZIP that runs without an installation.
    Portable {
        /// Folder with the compiled programs.
        #[arg(long)]
        programs: PathBuf,
        /// More files to put next to them.
        #[arg(long)]
        with: Vec<PathBuf>,
        target: PathBuf,
    },
    /// Pack the app for macOS the way the updater needs it.
    MacUpdate { app: PathBuf, target: PathBuf },
    /// Print what the changelog says about this version.
    Notes,
    /// Print the SemVer nightly version string for a commit ID (`0.1.0-nightly.YYYYMMDD+sha`).
    NightlyVersion {
        #[arg(long)]
        commit: String,
    },
    /// Describe the packages in a folder for the updater and sign the description with the key
    /// in XCVOXEL_UPDATE_PRIVATE_KEY.
    Describe {
        /// Tag of the release, like `v1.2.0` or `nightly`.
        #[arg(long)]
        tag: String,
        /// Release channel (`stable` or `nightly`).
        #[arg(long, default_value = "stable")]
        channel: String,
        /// Explicit SemVer version (required for nightly when not derived from `--commit`).
        #[arg(long)]
        version: Option<String>,
        /// Short Git commit ID included in the release manifest.
        #[arg(long)]
        commit: Option<String>,
        /// Markdown file with release notes instead of reading `CHANGELOG.md`.
        #[arg(long)]
        notes_file: Option<PathBuf>,
        /// Base repository URL used for package and release page links.
        #[arg(long)]
        repository: Option<String>,
        folder: PathBuf,
    },
}

fn main() -> ExitCode {
    let done = match Arguments::parse().task {
        Task::Keygen { private_key_file } => release::create_key(&private_key_file),
        Task::Licenses { target } => licenses::write(&target),
        Task::Portable { programs, with, target } => release::portable(&programs, &with, &target),
        Task::MacUpdate { app, target } => release::mac_update(&app, &target),
        Task::Notes => release::print_notes(),
        Task::NightlyVersion { commit } => release::print_nightly_version(&commit),
        Task::Describe { tag, channel, version, commit, notes_file, repository, folder } => {
            release::describe(release::DescribeOptions {
                tag,
                channel,
                version,
                commit,
                notes_file,
                repository,
                folder,
            })
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

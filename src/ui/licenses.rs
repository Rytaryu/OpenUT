use std::io;
use std::path::{Path, PathBuf};

const MISSING: &str = "同梱のライセンスフォルダーが見つかりません。";
const CANNOT_OPEN: &str = "ライセンスフォルダーを開けませんでした。";

#[cfg(windows)]
pub(super) fn open() -> Result<(), &'static str> {
    open_with(
        std::env::current_exe(),
        |dir| std::fs::metadata(dir).map(|metadata| metadata.is_dir()),
        launch_explorer,
    )
}

fn open_with(
    executable: io::Result<PathBuf>,
    is_directory: impl FnOnce(&Path) -> io::Result<bool>,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), &'static str> {
    let executable = executable.map_err(|_| CANNOT_OPEN)?;
    let directory = executable
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(CANNOT_OPEN)?
        .join("licenses");
    match is_directory(&directory) {
        Ok(true) => launch(&directory).map_err(|_| CANNOT_OPEN),
        Ok(false) => Err(MISSING),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(MISSING),
        Err(_) => Err(CANNOT_OPEN),
    }
}

#[cfg(windows)]
fn launch_explorer(directory: &Path) -> io::Result<()> {
    // Use the installed Explorer, without searching the application's directory or PATH.
    let windows = ["SystemRoot", "WINDIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|root| root.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?;
    std::process::Command::new(windows.join("explorer.exe"))
        .arg(directory)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executable() -> PathBuf {
        Path::new("packaged app").join("openut.exe")
    }

    #[test]
    fn opens_only_the_directory_next_to_the_executable() {
        let directory = Path::new("packaged app").join("licenses");
        let mut opened = None;
        let result = open_with(
            Ok(executable()),
            |path| {
                assert_eq!(path, directory);
                Ok(true)
            },
            |path| {
                opened = Some(path.to_owned());
                Ok(())
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(opened, Some(directory));
    }

    #[test]
    fn missing_folder_or_regular_file_shows_inline_message_without_launching() {
        for response in [Err(io::ErrorKind::NotFound.into()), Ok(false)] {
            assert_eq!(
                open_with(
                    Ok(executable()),
                    |_| response,
                    |_| panic!("unexpected launch")
                ),
                Err(MISSING),
            );
        }
    }

    #[test]
    fn unavailable_location_or_process_shows_inline_error() {
        assert_eq!(
            open_with(
                Err(io::ErrorKind::PermissionDenied.into()),
                |_| panic!("unexpected directory check"),
                |_| panic!("unexpected launch"),
            ),
            Err(CANNOT_OPEN),
        );
        assert_eq!(
            open_with(
                Ok(executable()),
                |_| Err(io::ErrorKind::PermissionDenied.into()),
                |_| panic!("unexpected launch"),
            ),
            Err(CANNOT_OPEN),
        );
        assert_eq!(
            open_with(
                Ok(executable()),
                |_| Ok(true),
                |_| Err(io::ErrorKind::PermissionDenied.into())
            ),
            Err(CANNOT_OPEN),
        );
    }
}

//! The config.io validators, also used before fetch publishes site names.
use crate::{names::PortableComponent, report::FileIo};

pub(crate) fn name(value: &str) -> Result<PortableComponent, crate::names::NameError> {
    PortableComponent::new(value)
}

pub(crate) fn names_collide(input: &str, output: &str) -> bool {
    crate::names::collision_key(input) == crate::names::collision_key(output)
}

pub(crate) fn description(input: Option<&str>, output: Option<&str>) -> Result<FileIo, String> {
    let input = input.map(name).transpose().map_err(|e| e.to_string())?;
    let output = output.map(name).transpose().map_err(|e| e.to_string())?;
    if input
        .as_ref()
        .zip(output.as_ref())
        .is_some_and(|(i, o)| names_collide(i.as_str(), o.as_str()))
    {
        return Err("io.input and io.output name the same file on some filesystems".into());
    }
    Ok(FileIo { input, output })
}

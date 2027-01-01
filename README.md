# MippRs

MippRs is a Windows app for making mipmaps and resizing textures in Skyrim SE and AE mods.
You can set up your folders and rules now. **This version cannot change textures yet.**

Run `mipprs.exe` on its own, outside Mod Organizer 2. Choose the folder with
`ModOrganizer.ini` and pick a profile. MippRs saves your settings in `mippr.toml` beside the program.

The Rust library re-exports Tessalith’s DDS mip tools at `30f886a48`.
Resize a texture, add missing mips or rebuild everything below the top mip.
Every edit preserves kept mips byte for byte. DXT3 stays DXT3.

See [alpha handling and examples](docs/backend.md).

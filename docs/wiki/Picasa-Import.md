# Picasa Import

Fotella can read Picasa metadata and copy it into Fotella's own data. It reads `.picasa.ini` files and never writes them.

## Import a Picasa library

1. Choose **File > Import Picasa Library...**.
2. Read the preview. It lists what the import would write.
3. Choose **Apply**. Apply fills only fields that Fotella does not have yet.
4. To reverse it, choose **File > Undo Picasa Import**. It removes exactly what that import wrote.

The dialog is titled "Import Picasa Library: Preview" before Apply and "Picasa Import: Done" after it. Apply is
unavailable when the preview has nothing to write.

![The File menu: Import Picasa Library... and Undo Picasa Import sit below Import From...](../../assets/screenshots/file-menu.png)

## Courtesy seeding

Apart from the menu command, Fotella also reads `.picasa.ini` files as a one-way source to seed metadata and filters.

Related pages: [Importing Photos](Importing-Photos.md), [Library and Albums](Library-and-Albums.md).

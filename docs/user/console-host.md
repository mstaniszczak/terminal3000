# The console host

The console host is the part that sits between Terminal 3000 and the program in a pane. Windows has its own, and Terminal 3000 uses it unless you add another one.

The other one is Microsoft's newer console host, the one Windows Terminal ships. It is two files:

- `conpty.dll`
- `OpenConsole.exe`

It is optional. Without the two files nothing is missing from the program.

An [installer](installing.md) from the releases page puts both files beside the program, so you have nothing to do. The script below is for a program you built, or to replace the files.

## Where the files go

Put **both** files in the folder of `t3k.exe`. Terminal 3000 does not look for them in the current folder or on `PATH`.

A library beside the program is loaded by it. So keep `t3k.exe` in a folder that other users cannot write to: whoever can put a file there can have their own code run inside your terminal.

## Get them with the script

The source comes with a script that downloads the two files and copies them into one folder. In PowerShell, in the folder with the source, run:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\get-conpty.ps1
```

| Option | Meaning |
|---|---|
| `-Destination <folder>` | The folder of `t3k.exe`. Without it, the files go to `target\release` of the source folder, where a [build](getting-started.md#build-it) puts the program. A folder that does not exist is created. For an installed program, give its installation folder; in Program Files that needs PowerShell run as administrator |
| `-Package <file>` | A package file that you have downloaded already. Without it the script downloads the package |

The script takes the 64-bit (x64) files from the package `Microsoft.Windows.Console.ConPTY` on nuget.org, in one version that is written into the script. It checks that:

- the package has the SHA-256 that is written into the script,
- each of the two files has a valid signature,
- the signer of each is Microsoft Corporation.

If a check fails, the script says which and copies nothing:

| Message contains | Meaning |
|---|---|
| `the package has the SHA-256 ..., not ...` | The file is not the expected package. With `-Package`, make sure it is the version the script names |
| `the package does not hold ...` | One of the two files is not in the package |
| `the signature of ... is not valid (...)` | Windows does not accept the signature of that file |
| `... is signed by '...', not by Microsoft Corporation` | The file has another signer |

When it has worked, the last line reads `conpty.dll and OpenConsole.exe <version> are in <folder>`.

Files that are already there are replaced, also while a terminal uses them. If an old file is still in use, the script warns `<file> is in use; delete it after closing Terminal 3000`. The file it names ends in `.old`.

Close Terminal 3000 and start it again after you add or replace the files, so that all its panes use them.

## See which one is in use

Choose **Help > About Terminal 3000**. The version line ends in the name of the console host:

| The line reads | Meaning |
|---|---|
| `Version <version>, console host: Windows` | The console host of Windows |
| `Version <version>, console host: OpenConsole` | The one in `OpenConsole.exe` |

The line says `OpenConsole` only once a pane has loaded `conpty.dll`, which happens when its shell is started. Before that it says `Windows`, also with both files in place.

## Only one of the two files

With one file alone, panes use the console host of Windows. When Terminal 3000 starts, it writes a line about this to [`error.log`](troubleshooting.md#log-files), and shows the same line on the bottom row of a pane, unless that pane already shows another message:

```
conpty.dll is beside t3k.exe but OpenConsole.exe is not, so panes use the console host of Windows; put both files there or remove conpty.dll
```

or

```
OpenConsole.exe is beside t3k.exe but conpty.dll is not, so panes use the console host of Windows; put both files there or remove OpenConsole.exe
```

## What is different with it

For [files sent through a session](dropping-files.md#much-to-send) over `ssh` and most other programs, Terminal 3000 estimates a shorter time with it. For containers on this computer, the estimate is the same with both.

A pane that you close within 3 seconds after its shell started has its shell ended at once. The same applies when you close its tab or its window.

[How text is laid out when a pane changes size](mouse-and-scrolling.md#when-a-pane-changes-size) is the same with either console host.

## Go back to the console host of Windows

Close Terminal 3000, all its windows. Then delete both files, `conpty.dll` and `OpenConsole.exe`, from the folder of `t3k.exe`. For an installed program, an upgrade with an installer that has them puts them back.

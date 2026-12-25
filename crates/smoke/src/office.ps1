# Drives one Office app over COM for office.rs. ASCII only: Windows PowerShell reads it without a BOM.
# Reads one command per line from stdin; answers "ok <base64 of UTF-8>" or "error <base64>".
param([string]$App)
$ErrorActionPreference = 'Stop'

function Reply($status, $text) {
    $bytes = [Text.Encoding]::UTF8.GetBytes([string]$text)
    [Console]::Out.WriteLine("$status $([Convert]::ToBase64String($bytes))")
    [Console]::Out.Flush()
}

function Open {
    $script:office = New-Object -ComObject "$App.Application"
    switch ($App) {
        'Word' {
            $office.Visible = $true
            $script:document = $office.Documents.Add()
            return $office.ActiveWindow.Hwnd
        }
        'PowerPoint' {
            $office.Visible = -1
            $script:document = $office.Presentations.Add()
            # ppLayoutTitle: the first shape is the title placeholder.
            $script:title = $document.Slides.Add(1, 1).Shapes.Item(1).TextFrame
            $title.TextRange.Select()
            return $office.HWND
        }
        'Excel' {
            $office.Visible = $true
            $script:document = $office.Workbooks.Add()
            [void]$office.Range('A1').Select()
            return $office.Hwnd
        }
    }
}

function Text {
    switch ($App) {
        'Word' { return $document.Content.Text.TrimEnd("`r") }
        'PowerPoint' { return $title.TextRange.Text }
        'Excel' { return [string]$office.Range('A1').Value2 }
    }
}

function Clear-Text {
    switch ($App) {
        'Word' { [void]$document.Content.Delete() }
        'PowerPoint' { $title.TextRange.Text = ''; $title.TextRange.Select() }
        'Excel' { [void]$office.Range('A1').ClearContents(); [void]$office.Range('A1').Select() }
    }
}

# Closes only the document we created, without saving. The app stays open if the user opened
# another document in it meanwhile.
function Close-Office {
    if (-not $office) { return }
    switch ($App) {
        'Word' { if ($document) { $document.Close([ref]0) }; $left = $office.Documents.Count }
        'PowerPoint' { if ($document) { $document.Saved = -1; $document.Close() }; $left = $office.Presentations.Count }
        'Excel' { if ($document) { $document.Close($false) }; $left = $office.Workbooks.Count }
    }
    if ($left -eq 0) { $office.Quit() }
}

try {
    Reply 'ok' (Open)
} catch {
    Reply 'error' $_
    Close-Office
    exit 1
}
# End of input means ime-smoke is gone: close the app as well.
while ($null -ne ($command = [Console]::In.ReadLine()) -and $command -ne 'close') {
    try {
        switch ($command) {
            'text' { Reply 'ok' (Text) }
            'clear' { Clear-Text; Reply 'ok' '' }
        }
    } catch {
        Reply 'error' $_
    }
}
try { Close-Office; Reply 'ok' '' } catch { Reply 'error' $_ }

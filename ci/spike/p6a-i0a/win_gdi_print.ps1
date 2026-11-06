# win_gdi_print.ps1 - draw a fixture spec to a printer DC with GDI (PowerShell 5.1, ASCII only).
# Usage: powershell -File win_gdi_print.ps1 -SpecPath spec.json -OutPath C:\x\out.pdf -Nonce abc123
#        [-Printer 'Microsoft Print to PDF'] [-AbortAfterStart]
# Raster mode: add -RasterPath base.rgb -RasterWidth 850 -RasterHeight 1100 -BandRows 256
# (raw top-down RGB8, read one band at a time, StretchDIBits per band; spec rects ignored).
# Exit codes: 0 completed, 1 error, 2 aborted (requested), 3 unknown (90 s bound hit).
param(
    [string]$SpecPath,
    [Parameter(Mandatory = $true)][string]$OutPath,
    [Parameter(Mandatory = $true)][string]$Nonce,
    [string]$Printer = 'Microsoft Print to PDF',
    [switch]$AbortAfterStart,
    [string]$RasterPath,
    [int]$RasterWidth = 850,
    [int]$RasterHeight = 1100,
    [int]$BandRows = 256
)
$ErrorActionPreference = 'Stop'

$src = @'
using System;
using System.Runtime.InteropServices;
using System.Threading;

public class GdiSpike
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DOCINFOW
    {
        public int cbSize;
        public string lpszDocName;
        public string lpszOutput;
        public string lpszDatatype;
        public int fwType;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int left, top, right, bottom; }

    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDCW(string driver, string device, string output, IntPtr devmode);
    [DllImport("gdi32.dll")] static extern int GetDeviceCaps(IntPtr hdc, int index);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern int StartDocW(IntPtr hdc, ref DOCINFOW di);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int StartPage(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int EndPage(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int EndDoc(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int AbortDoc(IntPtr hdc);
    [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll")] static extern IntPtr CreateSolidBrush(uint colorref);
    [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr h);
    [StructLayout(LayoutKind.Sequential)]
    public struct BMIH
    {
        public int biSize; public int biWidth; public int biHeight;
        public short biPlanes; public short biBitCount; public int biCompression;
        public int biSizeImage; public int biXPelsPerMeter; public int biYPelsPerMeter;
        public int biClrUsed; public int biClrImportant;
    }
    [DllImport("gdi32.dll")] static extern int SetStretchBltMode(IntPtr hdc, int mode);
    [DllImport("gdi32.dll", SetLastError = true)]
    static extern int StretchDIBits(IntPtr hdc, int xd, int yd, int wd, int hd,
        int xs, int ys, int ws, int hs, byte[] bits, ref BMIH bmi, uint usage, uint rop);
    [DllImport("user32.dll")] static extern int FillRect(IntPtr hdc, ref RECT r, IntPtr brush);

    // Inputs
    public string Printer, OutPath, Nonce;
    public bool AbortAfterStart;
    public int[] X, Y, W, H, R, G, B;
    public string RasterPath;
    public int RasterW, RasterH, BandRows;
    public bool RasterMode;
    public int Bands, BandFailures;
    public string BandRcs = "";
    // Results (-999 means the call was not reached)
    public int RcStartDoc = -999, RcStartPage = -999, RcEndPage = -999, RcEndDoc = -999, RcAbortDoc = -999;
    public int RcFillFailures = 0, RectsDrawn = 0;
    public bool DcCreated, DeleteDcOk;
    public int HorzRes, VertRes, LogPixelsX, LogPixelsY, PhysW, PhysH, PhysOffX, PhysOffY;
    public int JobId;
    public string Error;
    public bool Done;
    Thread t;

    public void Start()
    {
        t = new Thread(new ThreadStart(Run));
        t.IsBackground = true;
        t.Start();
    }
    public bool Wait(int ms) { return t.Join(ms); }

    void Run()
    {
        IntPtr dc = IntPtr.Zero;
        bool docStarted = false, docEnded = false;
        try
        {
            dc = CreateDCW(null, Printer, null, IntPtr.Zero);
            if (dc == IntPtr.Zero) throw new Exception("CreateDCW returned NULL");
            DcCreated = true;
            HorzRes = GetDeviceCaps(dc, 8);
            VertRes = GetDeviceCaps(dc, 10);
            LogPixelsX = GetDeviceCaps(dc, 88);
            LogPixelsY = GetDeviceCaps(dc, 90);
            PhysW = GetDeviceCaps(dc, 110);
            PhysH = GetDeviceCaps(dc, 111);
            PhysOffX = GetDeviceCaps(dc, 112);
            PhysOffY = GetDeviceCaps(dc, 113);

            DOCINFOW di = new DOCINFOW();
            di.cbSize = Marshal.SizeOf(typeof(DOCINFOW));
            di.lpszDocName = Nonce;
            di.lpszOutput = OutPath;
            di.lpszDatatype = null;
            di.fwType = 0;
            RcStartDoc = StartDocW(dc, ref di);
            if (RcStartDoc <= 0) throw new Exception("StartDocW returned " + RcStartDoc);
            JobId = RcStartDoc;
            docStarted = true;
            RcStartPage = StartPage(dc);
            if (RcStartPage <= 0) throw new Exception("StartPage returned " + RcStartPage);

            if (AbortAfterStart)
            {
                RcAbortDoc = AbortDoc(dc);
                docEnded = true;
                return;
            }

            double sx = LogPixelsX / 100.0, sy = LogPixelsY / 100.0;
            if (RasterMode) { DrawRaster(dc, sx, sy); }
            else {
            for (int i = 0; i < X.Length; i++)
            {
                RECT r;
                r.left = (int)Math.Round(X[i] * sx) - PhysOffX;
                r.top = (int)Math.Round(Y[i] * sy) - PhysOffY;
                r.right = (int)Math.Round((X[i] + W[i]) * sx) - PhysOffX;
                r.bottom = (int)Math.Round((Y[i] + H[i]) * sy) - PhysOffY;
                IntPtr br = CreateSolidBrush((uint)(R[i] | (G[i] << 8) | (B[i] << 16)));
                int fr = FillRect(dc, ref r, br);
                DeleteObject(br);
                if (fr == 0) RcFillFailures++; else RectsDrawn++;
            }
            }
            RcEndPage = EndPage(dc);
            if (RcEndPage <= 0) throw new Exception("EndPage returned " + RcEndPage);
            RcEndDoc = EndDoc(dc);
            docEnded = true;
            if (RcEndDoc <= 0) throw new Exception("EndDoc returned " + RcEndDoc);
        }
        catch (Exception ex)
        {
            Error = ex.Message;
            if (docStarted && !docEnded) { RcAbortDoc = AbortDoc(dc); }
        }
        finally
        {
            if (dc != IntPtr.Zero) DeleteDcOk = DeleteDC(dc);
            Done = true;
        }
    }

    void DrawRaster(IntPtr dc, double sx, double sy)
    {
        SetStretchBltMode(dc, 3); // COLORONCOLOR
        int rowBytes = RasterW * 3;
        int stride = (rowBytes + 3) & ~3;
        int destW = (int)Math.Round(RasterW * sx);
        byte[] raw = new byte[rowBytes * BandRows];
        byte[] dib = new byte[stride * BandRows];
        using (System.IO.FileStream fs = new System.IO.FileStream(RasterPath,
            System.IO.FileMode.Open, System.IO.FileAccess.Read, System.IO.FileShare.Read))
        {
            for (int row0 = 0; row0 < RasterH; row0 += BandRows)
            {
                int n = Math.Min(BandRows, RasterH - row0);
                int want = rowBytes * n, got = 0;
                while (got < want)
                {
                    int r = fs.Read(raw, got, want - got);
                    if (r <= 0) throw new Exception("raster file too short at row " + row0);
                    got += r;
                }
                Array.Clear(dib, 0, dib.Length);
                for (int y = 0; y < n; y++)
                {
                    int so = y * rowBytes, d = y * stride;
                    for (int x = 0; x < RasterW; x++)
                    {
                        dib[d + 3 * x] = raw[so + 3 * x + 2];
                        dib[d + 3 * x + 1] = raw[so + 3 * x + 1];
                        dib[d + 3 * x + 2] = raw[so + 3 * x];
                    }
                }
                BMIH bi = new BMIH();
                bi.biSize = Marshal.SizeOf(typeof(BMIH));
                bi.biWidth = RasterW;
                bi.biHeight = -n; // negative height = top-down
                bi.biPlanes = 1;
                bi.biBitCount = 24;
                bi.biCompression = 0;
                int yd0 = (int)Math.Round(row0 * sy) - PhysOffY;
                int yd1 = (int)Math.Round((row0 + n) * sy) - PhysOffY;
                int rc = StretchDIBits(dc, -PhysOffX, yd0, destW, yd1 - yd0,
                    0, 0, RasterW, n, dib, ref bi, 0, 0x00CC0020);
                Bands++;
                if (rc <= 0) BandFailures++;
                BandRcs += (BandRcs.Length > 0 ? "," : "") + rc;
            }
        }
    }
}
'@
Add-Type -TypeDefinition $src -Language CSharp

$rasterMode = [bool]$RasterPath
if ($rasterMode) {
    if (-not (Test-Path -LiteralPath $RasterPath)) { throw 'RasterPath not found' }
    $rects = @()
} else {
    if (-not $SpecPath) { throw 'SpecPath is required unless -RasterPath is given' }
    $spec = Get-Content -Raw -Path $SpecPath | ConvertFrom-Json
    $rects = @($spec.rects)
}
$n = $rects.Count
$g = New-Object GdiSpike
$g.RasterMode = $rasterMode
if ($rasterMode) {
    $g.RasterPath = $RasterPath
    $g.RasterW = $RasterWidth
    $g.RasterH = $RasterHeight
    $g.BandRows = $BandRows
}
$g.Printer = $Printer
$g.OutPath = $OutPath
$g.Nonce = $Nonce
$g.AbortAfterStart = [bool]$AbortAfterStart
if (-not $rasterMode) {
$g.X = [int[]]($rects | ForEach-Object { [int]$_.x })
$g.Y = [int[]]($rects | ForEach-Object { [int]$_.y })
$g.W = [int[]]($rects | ForEach-Object { [int]$_.w })
$g.H = [int[]]($rects | ForEach-Object { [int]$_.h })
$g.R = [int[]]($rects | ForEach-Object { [int]$_.rgb[0] })
$g.G = [int[]]($rects | ForEach-Object { [int]$_.rgb[1] })
$g.B = [int[]]($rects | ForEach-Object { [int]$_.rgb[2] })
}

if (Test-Path -LiteralPath $OutPath) { Remove-Item -LiteralPath $OutPath -Force }

$g.Start()
$finished = $g.Wait(90000)

$out = [ordered]@{
    nonce = $Nonce; printer = $Printer; out_path = $OutPath; spec_rects = $n
}
if (-not $finished) {
    $out.outcome = 'unknown'
    $out.reason = 'sequence did not finish within 90 s (possible hidden Save As dialog)'
    $out.job_id = $g.JobId
    $out.rc_StartDoc = $g.RcStartDoc
    $out.rc_StartPage = $g.RcStartPage
    $out | ConvertTo-Json -Compress
    [Environment]::Exit(3)
}

$exists = Test-Path -LiteralPath $OutPath
$size = 0; $magic = $false; $sha = $null
if ($exists) {
    $bytes = [System.IO.File]::ReadAllBytes($OutPath)
    $size = $bytes.Length
    if ($size -ge 4) {
        $magic = ($bytes[0] -eq 0x25 -and $bytes[1] -eq 0x50 -and $bytes[2] -eq 0x44 -and $bytes[3] -eq 0x46)
    }
    $h = [System.Security.Cryptography.SHA256]::Create()
    $sha = ([BitConverter]::ToString($h.ComputeHash($bytes))).Replace('-', '').ToLower()
}
if ($g.Error) { $outcome = 'error' }
elseif ($AbortAfterStart) { $outcome = 'aborted' }
else { $outcome = 'completed' }

$out.outcome = $outcome
$out.error = $g.Error
$out.job_id = $g.JobId
$out.rc_StartDoc = $g.RcStartDoc
$out.rc_StartPage = $g.RcStartPage
$out.rc_EndPage = $g.RcEndPage
$out.rc_EndDoc = $g.RcEndDoc
$out.rc_AbortDoc = $g.RcAbortDoc
$out.raster_mode = $rasterMode
$out.bands = $g.Bands
$out.band_failures = $g.BandFailures
$out.band_rcs = $g.BandRcs
$out.rects_drawn = $g.RectsDrawn
$out.fill_failures = $g.RcFillFailures
$out.dc_created = $g.DcCreated
$out.delete_dc_ok = $g.DeleteDcOk
$out.caps = [ordered]@{
    HORZRES = $g.HorzRes; VERTRES = $g.VertRes
    LOGPIXELSX = $g.LogPixelsX; LOGPIXELSY = $g.LogPixelsY
    PHYSICALWIDTH = $g.PhysW; PHYSICALHEIGHT = $g.PhysH
    PHYSICALOFFSETX = $g.PhysOffX; PHYSICALOFFSETY = $g.PhysOffY
}
$out.output_exists = $exists
$out.output_size = $size
$out.output_starts_with_pdf = $magic
$out.output_sha256 = $sha
$out | ConvertTo-Json -Compress -Depth 4
switch ($outcome) { 'completed' { exit 0 } 'aborted' { exit 2 } default { exit 1 } }

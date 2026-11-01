# Face-name migration: design analysis

Source: Gemini (Argon) via the Safari web chat, 2026-10-15, at the coordinator's request. Produced when the
Antigravity workstream was unavailable (subscription quota exhausted for roughly 163 hours).

How to read this document: it is a *proposal*, not a finding. The author had no access to a legacy library
and could not inspect any of the artefacts it reasons about. It states plainly what it considers proven
versus unproven, and its "proven" list is restricted to what this project already recovered by reverse
engineering. The ranked hypotheses and the experiment design in sections 2 and 3 are its reasoning, and are
useful as a plan. Nothing it asserts about the actual link between a person and a face rectangle should be
treated as established until the experiment has been run.

---

1. Proven vs. Unproven Architecture
Proven

Columnar Storage: imagedata.*, catdata.*, and albumdata.* files share a 20-byte header (0x3fcccccd, type_tag, 2u32, type_tag, count: u32) followed by count contiguous elements.

Columnar Field Existence: imagedata contains six face-related columns: personalbumid, facequality, facerect, deferredface, facerectdata, personalbumrecs, and peoplealbumchecksum.

Sidecar Syntax: the legacy sidecar stores per-file keys, including IIDLIST_%s=%s, crop=rect64(...), and face rectangles serialized using rect64(...).

Landmark Syntax: Face geometry strings exist in the format conf(%.3f),pan(%.3f),leye(...),reye(...),mouth(...).

Auxiliary Artefacts: contacts.xml, facetemplatesV2.db, facetemplates_0.db, facetemplates_index.db, and profilephotos.db exist in the library directory.

Unproven (Explicit Unknowns)

Row-to-File Resolution: How a row index i
i in imagedata.* resolves to a concrete file path (likely via imagedata.filename—if it exists—plus imagedata.parent indexing into catdata or albumdata, or via uid64).

1-to-N
N Cardinality in Fixed-Stride Columns: A single photo can contain N
N faces, yet fixed-stride column files store one element per row. It is unproven whether multi-face arrays are packed into strings (0x13320000 / 0x13320006), stored via secondary indirection tables, or delimiter-separated.

The rect64 Bit Layout: Whether the 64-bit integer inside rect64(%x) is four packed u16 normalized coordinates (left, top, right, bottom divided by 65536
65536) or fixed-point floats.

Person ID Foreign Key: What string or integer format identifies a person inside contacts.xml, and whether that exact token appears in the legacy sidecar (faces= or IIDLIST_) or imagedata.personalbum*.

Positional Alignment: If facerect and personalbumrecs both hold multiple items per image, whether index k
k in the rectangle list strictly corresponds to index k
k in the person list.

2. Candidate Mapping Hypotheses (Ranked by Confidence)
Rank 1: the legacy sidecar + contacts.xml (High Confidence)

Mechanism: the legacy sidecar stores face associations directly under each [filename.jpg] section alongside rect64(...) tokens and person IDs (either via a key like faces=rect64(...),<person_id> or cross-referenced with [Contacts2] / IIDLIST_%s=%s), where <person_id> is a 16-hex-char hash or string key resolving to a <contact id="..."> entry in contacts.xml.

Reasoning: the legacy photo manager's core design principle was portability via the legacy sidecars so metadata survived folder moves outside the database. Putting the rect64 and contact hash in the legacy sidecar satisfies this invariant without requiring binary column reconstruction.

Rank 2: imagedata Columns (facerect, facerectdata, personalbumrecs, personalbumid) + contacts.xml (Medium-High Confidence)

Mechanism: For image row i
i:

facerectdata (likely 0x13320000 string) holds the landmark string conf(...),pan(...),leye(...) and/or serialized rect64 list.

facerect (likely 0x13320004 u64) holds the primary or first 64-bit bounding box.

personalbumrecs (string or pooled string 0x13320006) holds a delimited list of person/album tokens matching contacts.xml or catdata.token.

personalbumid (u32 or pooled string) holds the primary person ID when count =
1
=1.

peoplealbumchecksum (u32/u64) is a dirty-check hash of the legacy sidecar face state used to detect out-of-band edits (matching the pattern of catdata.inisync and imagedata.fdbhash).

Reasoning: the legacy photo manager caches all the legacy sidecar data in imagedata.* for instant UI rendering at startup. This path is necessary for photos whose folders were read-only or where the legacy sidecar was not yet flushed.

Rank 3: facetemplates*.db / profilephotos.db (Low Confidence for Name Mapping)

Mechanism: Binary blobs storing feature vectors (eigenfaces/embeddings) for clustering unnamed faces and matching them against named centroids, plus cached avatar thumbnails (profilephotos.db).

Reasoning: Biometric template caches are downstream of naming or upstream of suggestions; they are unnecessary for migrating committed user annotations and should be ignored if Rank 1 or 2 succeeds.

3. Minimum Disambiguation Experiment
Setup

Provision a clean legacy photo manager 3.9 environment with an empty database directory (%LocalAppData%\Google\Legacy2\db3 and \contacts).

Create folder C:\test_album\ containing three synthetic 1000
×
1000
1000×1000px JPEGs:

img0_noface.jpg: solid grey.

img1_oneface.jpg: synthetic/stock portrait positioned entirely in the top-left quadrant (x
∈
[
100
,
300
]
,
y
∈
[
100
,
300
]
x∈[100,300],y∈[100,300]).

img2_twofaces.jpg: two faces at known, asymmetric coordinates (e.g., left half vs. right half).

Launch the legacy photo manager, let indexing settle, and snapshot db3/, contacts/, and C:\test_album\legacy-sidecar as State A (Detected, Unnamed).

In legacy UI:

Name the single face in img1_oneface.jpg as "Alice_Test_Alpha".

In img2_twofaces.jpg, name the left face "Alice_Test_Alpha" and the right face "Bob_Test_Beta".

Close the legacy photo manager cleanly (forcing INI and DB flush) and snapshot as State B (Named).

Inspection Protocol

contacts.xml: Diff State A vs. B. Extract the exact XML element attributes (id, name, display) generated for "Alice_Test_Alpha" and "Bob_Test_Beta". Record the exact byte string of Alice's ID (I
D
A
ID 
A
​	
 ) and Bob's ID (I
D
B
ID 
B
​	
 ).

C:\test_album\legacy-sidecar: Diff State A vs. B.

Locate rect64(...) under [img1_oneface.jpg]. Unpack the 64-bit hex payload as four big-endian u16 values (
u
0
,
u
1
,
u
2
,
u
3
)
(u 
0
​	
 ,u 
1
​	
 ,u 
2
​	
 ,u 
3
​	
 ) and compute u
k
/
65536.0
×
1000
u 
k
​	
 /65536.0×1000. Verify they match [
100
,
100
,
300
,
300
]
[100,100,300,300] within detector margin (±
30
±30px).

Check whether I
D
A
ID 
A
​	
  and I
D
B
ID 
B
​	
  appear verbatim next to the rect64 tokens or under an [IIDLIST] / [Contacts2] section.

imagedata.* Header & Type Audit: For personalbumid, facerect, facerectdata, personalbumrecs, and peoplealbumchecksum:

Read the 20-byte header: record type_tag at offset 0x04 and count at 0x10 (expect count == 3 or 4 depending on folder row).

imagedata.* Value Diff (State A vs. B across rows 0
,
1
,
2
0,1,2):

Compare row 0 (no faces), row 1 (1 face), and row 2 (2 faces).

In facerect and facerectdata, check how row 2 packs two faces vs. row 1's one face (e.g., semicolon-delimited string in 0x13320000 vs. offset into another table).

Search all db3/* files for the raw ASCII/UTF-16 bytes of I
D
A
ID 
A
​	
 , I
D
B
ID 
B
​	
 , "Alice_Test_Alpha", and the rect64 integer value from step 2.

4. Fallback & Honest Degradation Policy

If the link between person names and coordinates cannot be deterministically verified for a record or library:

What to Import:

All proven photo metadata: stars, captions, keywords, rotations, crops, and album memberships.

People Tags as Flat Keywords (Opt-in Fallback): If a photo can be linked to a person name (contacts.xml), but the specific rect64 coordinate pairing is ambiguous (e.g., 2 names and 3 rectangles with unknown ordering), attach "Person: <Name>" as a photo-level tag/person association without a bounding box.

Unlabeled Face Boxes: If rect64 coordinates are parsed cleanly from the legacy sidecar or facerect, import them as unnamed detected face regions so fotella does not need to re-run detection.

What to Refuse:

Never guess or zip-pair multiple face rectangles to multiple names on a multi-face photo without a proven index/delimiter invariant. Swapping names between faces silently corrupts user data.

Refuse binary heuristics against facetemplates*.db.

User Communication:

Present an explicit post-import summary: "Imported X face tags with exact positions. For Y multi-face photos where the legacy photo manager's database format could not unambiguously pair names to boxes, we attached the people's names to the photo without drawing face boxes so no one is mislabeled."

5. Rust Reader Module API Surface
Rust
use std::path::Path;

/// Normalized bounding box in [0.0, 1.0] image-relative coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalizedRect { pub left: f32, pub top: f32, pub right: f32, pub bottom: f32 }

/// Optional facial landmarks parsed from `conf(...),pan(...),leye(...),reye(...),mouth(...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceLandmarks { pub confidence: f32, pub pan: f32, pub left_eye: (f32, f32), pub right_eye: (f32, f32), pub mouth: (f32, f32) }

/// A resolved person identity from `contacts.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact { pub id: String, pub display_name: String, pub email: Option<String> }

/// The confidence level of a migrated face annotation on a specific image.
#[derive(Debug, Clone, PartialEq)]
pub enum FaceAssignment {
    /// Both bounding box and contact identity are unambiguously linked.
    Matched { rect: NormalizedRect, contact_id: String, landmarks: Option<FaceLandmarks> },
    /// A bounding box was recovered, but no person name is linked to it.
    UnnamedRect { rect: NormalizedRect, landmarks: Option<FaceLandmarks> },
    /// A person is confirmed to be in the photo, but their specific bounding box could not be disambiguated.
    UnpositionedContact { contact_id: String },
}

/// Non-panicking error type covering I/O, bad magic (`0x3fcccccd`), truncated strides, and syntax errors.
#[derive(Debug)]
pub enum IniReadError { Io(std::io::Error), BadHeaderMagic(u32), UnknownTypeTag(u32), TruncatedColumn, MalformedSyntax(String) }

/// Raw reader for a single the legacy photo manager PMP column file (`imagedata.*`, `catdata.*`, `albumdata.*`).
pub struct PmpColumnReader<'a> { _data: &'a [u8], _type_tag: u32, _count: u32 }

/// Validates the 20-byte header (`0x3fcccccd`, matching type tags, count) and returns a zero-copy reader over `bytes`.
pub fn open_pmp_column(bytes: &[u8]) -> Result<PmpColumnReader<'_>, IniReadError>;

/// Unpacks a legacy photo manager `rect64(...)` 64-bit integer into normalized `[0.0, 1.0]` coordinates, validating `left <= right` and `top <= bottom`.
pub fn decode_rect64(packed: u64) -> Result<NormalizedRect, IniReadError>;

/// Parses a `conf(...),pan(...),leye(...),reye(...),mouth(...)` geometry string into `FaceLandmarks`.
pub fn parse_face_landmarks(raw: &str) -> Result<FaceLandmarks, IniReadError>;

/// Parses `contacts.xml` bytes into a lookup list of `Contact` records without panicking on malformed XML.
pub fn parse_contacts_xml(xml_bytes: &[u8]) -> Result<Vec<Contact>, IniReadError>;

/// Parses a legacy sidecar file from raw bytes, returning a map of filename to extracted `FaceAssignment` records.
pub fn parse_ini_faces(ini_bytes: &[u8]) -> Result<std::collections::HashMap<String, Vec<FaceAssignment>>, IniReadError>;

/// High-level coordinator that reads `db3/` and the legacy sidecars to yield per-file face assignments and non-fatal warnings.
pub fn read_library_faces(db3_dir: &Path, contacts_xml: &Path) -> Result<Vec<(std::path::PathBuf, Vec<FaceAssignment>)>, IniReadError>;
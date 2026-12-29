// The C interface of tinker-archive's RAR component.
//
// This file is not part of the official UnRAR source, but it is built into it
// and relies on its internals, so the UnRAR condition applies to the result:
//
//   "UnRAR source code may be used in any software to handle RAR archives
//   without limitations free of charge, but cannot be used to develop RAR
//   (WinRAR) compatible archiver and to re-create RAR compression algorithm,
//   which is proprietary. Distribution of modified UnRAR source code in
//   separate form or as a part of other software is permitted, provided that
//   full text of this paragraph, starting from "UnRAR source code" words, is
//   included in license, or in documentation if license is not available, and
//   in source code comments of resulting package."
//
// The files under vendor/unrar are unmodified. dll.cpp is compiled by being
// included here, so that this file can reach the objects behind a handle.
//
// Nothing here can make UnRAR write to disk. UnRAR creates files only when its
// test flag is off; this file never calls RARProcessFile with RAR_EXTRACT and
// sets the test flag itself wherever it decodes.
//
// None of these functions may be called from two threads at once, even on
// different handles: UnRAR keeps its error state in one global object. The Rust
// wrapper holds a process-wide lock around every call.

#include "dll.cpp"

#include <new>

#if defined(_UNIX) && !defined(_APPLE)
#include <locale.h>
namespace {
// UnRAR converts names with the C library's locale, which a Rust program leaves
// at "C". This sets a UTF-8 one for the calling thread only, and puts the old
// one back.
class Utf8Locale {
  locale_t Old = (locale_t)0;

 public:
  Utf8Locale() {
    static locale_t Utf8 = [] {
      const char *Names[] = {"C.UTF-8", "C.utf8", "en_US.UTF-8"};
      for (const char *Name : Names) {
        locale_t Made = newlocale(LC_CTYPE_MASK, Name, (locale_t)0);
        if (Made != (locale_t)0)
          return Made;
      }
      return (locale_t)0;
    }();
    if (Utf8 != (locale_t)0)
      Old = uselocale(Utf8);
  }
  ~Utf8Locale() {
    if (Old != (locale_t)0)
      uselocale(Old);
  }
};
}  // namespace
#else
namespace {
class Utf8Locale {
 public:
  Utf8Locale() {}
};
}  // namespace
#endif

extern "C" {

// What the callback is told.
enum { TKA_DATA = 1, TKA_VOLUME_MISSING = 2, TKA_VOLUME_OPENED = 3 };

// Returns 0 to carry on, anything else to stop. It must not throw.
typedef int (*tka_callback)(void *User, int What, const void *Data, size_t Size);

enum {
  TKA_SPLIT_BEFORE = 1 << 0,
  TKA_SPLIT_AFTER = 1 << 1,
  TKA_ENCRYPTED = 1 << 2,
  TKA_SOLID = 1 << 3,
  TKA_DIRECTORY = 1 << 4,
  TKA_HAS_MTIME = 1 << 5,
  TKA_UNIX_HOST = 1 << 6,
  TKA_UNKNOWN_SIZE = 1 << 7,
  TKA_RAR5 = 1 << 8,
  TKA_UNICODE_NAME = 1 << 9,
  TKA_HAS_CRC32 = 1 << 10,
  TKA_HAS_BLAKE2 = 1 << 11,
  TKA_PASSWORD_CHECK = 1 << 12,
  TKA_DIRECTORY_TARGET = 1 << 13,
};

struct tka_header {
  uint64_t unpacked_size;
  uint64_t packed_size;  // Of the part in this volume.
  uint64_t window_size;
  int64_t mtime_ns;  // Since 1970.
  uint32_t flags;
  uint32_t attributes;
  uint32_t unp_ver;
  uint32_t method;  // 0 is stored.
  uint32_t crc32;
  uint32_t redirection;
  uint32_t local[6];  // Year to second, in the local zone.
  // Valid until the next call on the handle.
  const uint32_t *name;
  size_t name_len;
  const uint32_t *target;
  size_t target_len;
};

struct tka_archive {
  DataSet *data = nullptr;
  tka_callback callback = nullptr;
  void *user = nullptr;
  wchar_t password[MAXPASSWORD] = {};
  bool has_password = false;
  bool asked_password = false;
  // The main header of a RAR 1.5 to 4 archive did not match its checksum.
  bool main_damaged = false;
  std::vector<uint32_t> name;
  std::vector<uint32_t> target;
};

}  // extern "C"

namespace {

std::wstring FromUnits(const uint32_t *Units, size_t Length) {
  std::wstring Text;
  Text.reserve(Length);
  for (size_t I = 0; I < Length; I++)
    Text.push_back((wchar_t)Units[I]);
  return Text;
}

void ToUnits(const std::wstring &Text, std::vector<uint32_t> &Units) {
  Units.clear();
  Units.reserve(Text.size());
  for (wchar_t C : Text)
    Units.push_back((uint32_t)C);
}

int CALLBACK Callback(UINT Message, LPARAM User, LPARAM P1, LPARAM P2) {
  tka_archive *A = (tka_archive *)User;
  switch (Message) {
    case UCM_PROCESSDATA:
      return A->callback(A->user, TKA_DATA, (const void *)P1, (size_t)P2) == 0
                 ? 1
                 : -1;
    case UCM_NEEDPASSWORDW:
      A->asked_password = true;
      if (!A->has_password || P2 <= 0)
        return -1;
      wcsncpyz((wchar_t *)P1, A->password, (size_t)P2);
      return 1;
    case UCM_NEEDPASSWORD:
      return -1;
    case UCM_CHANGEVOLUMEW: {
      try {
        std::vector<uint32_t> Name;
        ToUnits((const wchar_t *)P1, Name);
        int What = P2 == RAR_VOL_ASK ? TKA_VOLUME_MISSING : TKA_VOLUME_OPENED;
        if (A->callback(A->user, What, Name.data(), Name.size()) != 0)
          return -1;
      } catch (std::bad_alloc &) {
        return -1;
      }
      // Asked for a volume that is not there: there is nobody to ask.
      return P2 == RAR_VOL_ASK ? -1 : 1;
    }
    case UCM_CHANGEVOLUME:
      return P2 == RAR_VOL_ASK ? -1 : 1;
    default:
      // Including UCM_LARGEDICT: the limit was set from what was reserved.
      return -1;
  }
}

// What ProcessFile in dll.cpp does for RAR_TEST, except that the
// service records after a file (comments, NTFS streams, permissions) are passed
// over instead of being processed: their data would arrive mixed with the
// file's, and their dictionary sizes are not checked.
int Decode(DataSet *Data) {
  try {
    Data->Cmd.DllError = 0;
    Data->Cmd.DllOpMode = RAR_TEST;
    Data->Cmd.ExtrPath.clear();
    Data->Cmd.DllDestName.clear();
    Data->Cmd.Command = L"T";
    Data->Cmd.Test = true;
    bool Repeat = false;
    Data->Extract.ExtractCurrentFile(Data->Arc, Data->HeaderSize, Repeat);
    // Taken now: what the reads below find belongs to what comes next.
    RAR_EXIT Found = ErrHandler.GetErrorCode();
    bool Broken = Data->Arc.BrokenHeader;
    uint ServiceCount = 0;
    while (Data->Arc.IsOpened() && Data->Arc.ReadHeader() != 0 &&
           Data->Arc.GetHeaderType() == HEAD_SERVICE) {
      Data->Arc.SeekToNext();
      if (++ServiceCount > 1024)
        return ERAR_BAD_ARCHIVE;
    }
    Data->Arc.Seek(Data->Arc.CurBlockPos, SEEK_SET);
    Data->Arc.BrokenHeader = Broken;
    return Data->Cmd.DllError != 0 ? Data->Cmd.DllError : RarErrorToDll(Found);
  } catch (std::bad_alloc &) {
    return ERAR_NO_MEMORY;
  } catch (std::length_error &) {
    return ERAR_NO_MEMORY;
  } catch (RAR_EXIT ErrCode) {
    return Data->Cmd.DllError != 0 ? Data->Cmd.DllError
                                   : RarErrorToDll(ErrCode);
  }
}

// RAR 1.5 to 4 can keep a file's comment inside the file's header, and the
// header's checksum leaves it out. UnRAR checks such a header once more over all
// of it, which cannot match, and reports damage. It also reports some old
// service blocks that it does not know how to check. Its own program counts
// these and goes on; its DLL stops.
//
// Reads the headers from From again, one at a time, and says where they lead if
// every complaint is one of those two.
enum class Complaints { Real, KnownBeforeFile, KnownBeforeEnd };

Complaints JudgeHeaders(Archive &Arc, int64 From) {
  Arc.Seek(From, SEEK_SET);
  for (unsigned Count = 0; Count < 4096; Count++) {
    ErrHandler.Clean();
    size_t Size = Arc.ReadHeader();
    uint Errors = ErrHandler.GetErrorCount();
    if (Size == 0)
      return Errors == 0 ? Complaints::KnownBeforeEnd : Complaints::Real;
    HEADER_TYPE Type = Arc.GetHeaderType();
    // A file header with a comment is always complained about once; a second
    // complaint means the part that is checked does not match either.
    if (Type == HEAD_FILE)
      return Errors <= (Arc.FileHead.CommentInHeader ? 1u : 0u)
                 ? Complaints::KnownBeforeFile
                 : Complaints::Real;
    if (Type == HEAD_ENDARC)
      return Errors == 0 ? Complaints::KnownBeforeEnd : Complaints::Real;
    if (Errors != 0 && Type != HEAD3_OLDSERVICE)
      return Complaints::Real;
    Arc.SeekToNext();
  }
  return Complaints::Real;
}

// Whether the main header of an open RAR 1.5 to 4 archive matches its checksum.
// Leaves the archive where it was.
bool MainHeaderIsSound(Archive &Arc) {
  int64 Position = Arc.Tell();
  int64 Current = Arc.CurBlockPos, Next = Arc.NextBlockPos;
  bool First = Arc.FirstVolume;
  Arc.Seek(Arc.GetStartPos() - Arc.MainHead.HeadSize, SEEK_SET);
  ErrHandler.Clean();
  bool Sound = Arc.ReadHeader() != 0 && ErrHandler.GetErrorCount() == 0;
  Arc.Seek(Position, SEEK_SET);
  Arc.CurBlockPos = Current;
  Arc.NextBlockPos = Next;
  Arc.FirstVolume = First;
  ErrHandler.Clean();
  return Sound;
}

// Turns every exception into a code: none may cross into Rust.
template <class F>
int Guarded(F Body) {
  try {
    Utf8Locale Locale;
    ErrHandler.Clean();
    return Body();
  } catch (std::bad_alloc &) {
    return ERAR_NO_MEMORY;
  } catch (std::length_error &) {
    return ERAR_NO_MEMORY;
  } catch (RAR_EXIT ErrCode) {
    return RarErrorToDll(ErrCode);
  } catch (...) {
    return ERAR_UNKNOWN;
  }
}

}  // namespace

extern "C" {

tka_archive *tka_unrar_new(tka_callback Callback_, void *User) {
  tka_archive *A = new (std::nothrow) tka_archive;
  if (A != nullptr) {
    A->callback = Callback_;
    A->user = User;
  }
  return A;
}

void tka_unrar_free(tka_archive *A) {
  if (A == nullptr)
    return;
  Guarded([&] {
    if (A->data != nullptr) {
      DataSet *Data = A->data;
      A->data = nullptr;
      RARCloseArchive((HANDLE)Data);
    }
    return 0;
  });
  cleandata(A->password, sizeof(A->password));
  delete A;
}

// A null pointer clears the password.
void tka_unrar_set_password(tka_archive *A, const uint32_t *Units,
                            size_t Length) {
  cleandata(A->password, sizeof(A->password));
  A->has_password = Units != nullptr && Length > 0;
  A->asked_password = false;
  if (A->has_password)
    for (size_t I = 0; I < Length && I + 1 < MAXPASSWORD; I++)
      A->password[I] = (wchar_t)Units[I];
  if (A->data != nullptr)
    Guarded([&] {
      if (A->has_password)
        A->data->Cmd.Password.Set(A->password);
      else
        A->data->Cmd.Password.Clean();
      return 0;
    });
}

int tka_unrar_asked_password(const tka_archive *A) {
  return A->asked_password ? 1 : 0;
}

// Mode is RAR_OM_LIST, RAR_OM_EXTRACT or RAR_OM_LIST_INCSPLIT.
int tka_unrar_open(tka_archive *A, const uint32_t *Path, size_t Length,
                   unsigned Mode, unsigned Threads, unsigned MaxAllocMb,
                   uint32_t *Flags) {
  return Guarded([&]() -> int {
    std::wstring Name = FromUnits(Path, Length);
    std::vector<wchar_t> Buffer(Name.begin(), Name.end());
    Buffer.push_back(0);
    RAROpenArchiveDataEx R{};
    R.ArcNameW = Buffer.data();
    R.OpenMode = Mode;
    R.Callback = Callback;
    R.UserData = (LPARAM)A;
    R.MaxAllocate = MaxAllocMb;
    HANDLE Handle = RAROpenArchiveEx(&R);
    if (Handle == nullptr)
      return R.OpenResult != 0 ? R.OpenResult : ERAR_BAD_ARCHIVE;
    DataSet *Data = (DataSet *)Handle;
    if (Threads != 0 && Threads != Data->Cmd.Threads) {
      // The extractor reads the thread count only when it is made.
      Data->Cmd.Threads = Threads;
      Data->Extract.~CmdExtract();
      // If this throws, the handle is half built and is left alone for good.
      new (&Data->Extract) CmdExtract(&Data->Cmd);
      Data->Extract.ExtractArchiveInit(Data->Arc);
    }
    if (A->has_password)
      Data->Cmd.Password.Set(A->password);
    A->data = Data;
    A->main_damaged = false;
    // UnRAR reads ahead to the first file while opening, and what it thought of
    // that header is not forgotten. It is read again when it is asked for.
    if (Data->Arc.Format == RARFMT15 && Data->Arc.BrokenHeader &&
        !Data->Arc.FailedHeaderDecryption) {
      A->main_damaged = !MainHeaderIsSound(Data->Arc);
      Data->Arc.BrokenHeader = false;
    }
    *Flags = R.Flags;
    return R.OpenResult;
  });
}

// The largest dictionary the decoder may allocate from now on.
void tka_unrar_set_window_limit(tka_archive *A, uint64_t Bytes) {
  if (A->data != nullptr)
    A->data->Cmd.WinSizeLimit = Bytes;
}

int tka_unrar_read_header(tka_archive *A, tka_header *Out) {
  return Guarded([&]() -> int {
    DataSet *Data = A->data;
    Data->Cmd.DllError = 0;
    Data->HeaderSize = 0;
    int64 From = Data->Arc.Tell();
    std::wstring Volume = Data->Arc.FileName;
    RARHeaderDataEx Ignored{};
    int Code = RARReadHeaderEx((HANDLE)Data, &Ignored);
    // After a failed decryption UnRAR reads no more, so there is nothing to
    // judge: reading again would raise no complaint.
    if (Code == ERAR_BAD_DATA && Data->Arc.Format == RARFMT15 &&
        !Data->Arc.FailedHeaderDecryption) {
      // If the read went on to the next volume, start after its main header.
      if (Data->Arc.FileName != Volume)
        From = Data->Arc.GetStartPos();
      Complaints Found = JudgeHeaders(Data->Arc, From);
      if (Found == Complaints::KnownBeforeFile && Data->HeaderSize > 0)
        Code = ERAR_SUCCESS;
      else if (Found == Complaints::KnownBeforeEnd && Data->HeaderSize <= 0)
        Code = ERAR_END_ARCHIVE;
      if (Code != ERAR_BAD_DATA) {
        Data->Arc.BrokenHeader = false;
        ErrHandler.Clean();
      }
    }
    if (Code == ERAR_END_ARCHIVE && A->main_damaged)
      return ERAR_BAD_DATA;
    // UnRAR notes that an archive stops too early and still calls it the end.
    // A RAR 5 archive also always has an end block.
    if (Code == ERAR_END_ARCHIVE &&
        (ErrHandler.GetErrorCode() != RARX_SUCCESS ||
         (Data->Arc.Format == RARFMT50 &&
          Data->Arc.GetHeaderType() != HEAD_ENDARC)))
      return ERAR_EREAD;
    if (Code != ERAR_SUCCESS)
      return Code;

    Archive &Arc = Data->Arc;
    FileHeader &Hd = Arc.FileHead;
    bool Rar5 = Arc.Format == RARFMT50;
    uint32_t Flags = 0;
    if (Hd.SplitBefore)
      Flags |= TKA_SPLIT_BEFORE;
    if (Hd.SplitAfter)
      Flags |= TKA_SPLIT_AFTER;
    if (Hd.Encrypted)
      Flags |= TKA_ENCRYPTED;
    if (Hd.Solid)
      Flags |= TKA_SOLID;
    if (Hd.Dir)
      Flags |= TKA_DIRECTORY;
    if (Hd.HSType == HSYS_UNIX)
      Flags |= TKA_UNIX_HOST;
    if (Hd.UnknownUnpSize)
      Flags |= TKA_UNKNOWN_SIZE;
    if (Rar5)
      Flags |= TKA_RAR5;
    if (Arc.Format == RARFMT15 && (Hd.Flags & LHD_UNICODE) != 0)
      Flags |= TKA_UNICODE_NAME;
    if (Hd.DirTarget)
      Flags |= TKA_DIRECTORY_TARGET;
    if (Rar5 && Hd.Encrypted && Hd.UsePswCheck && !Arc.BrokenHeader)
      Flags |= TKA_PASSWORD_CHECK;
    // With a hash key, the stored value is keyed by the password.
    if (!Hd.UseHashKey && !Hd.SplitAfter) {
      if (Hd.FileHash.Type == HASH_CRC32 || Hd.FileHash.Type == HASH_RAR14)
        Flags |= TKA_HAS_CRC32;
      if (Hd.FileHash.Type == HASH_BLAKE2)
        Flags |= TKA_HAS_BLAKE2;
    }

    Out->unpacked_size =
        Hd.UnknownUnpSize ? UINT64_MAX : (uint64_t)Max(Hd.UnpSize, 0);
    Out->packed_size = (uint64_t)Max(Hd.PackSize, 0);
    Out->window_size = Hd.Dir ? 0 : Hd.WinSize;
    Out->mtime_ns = 0;
    memset(Out->local, 0, sizeof(Out->local));
    if (Hd.mtime.IsSet()) {
      Flags |= TKA_HAS_MTIME;
      Out->mtime_ns = (int64_t)Hd.mtime.GetUnixNS();
      RarLocalTime Local;
      Hd.mtime.GetLocal(&Local);
      const uint Fields[6] = {Local.Year, Local.Month,  Local.Day,
                              Local.Hour, Local.Minute, Local.Second};
      for (size_t I = 0; I < 6; I++)
        Out->local[I] = Fields[I];
    }
    Out->flags = Flags;
    Out->attributes = Hd.FileAttr;
    Out->unp_ver = Hd.UnpVer;
    Out->method = Hd.Method;
    Out->crc32 = Hd.FileHash.CRC32;
    Out->redirection = (uint32_t)Hd.RedirType;
    ToUnits(Hd.FileName, A->name);
    ToUnits(Hd.RedirType == FSREDIR_NONE ? std::wstring() : Hd.RedirName,
            A->target);
    Out->name = A->name.data();
    Out->name_len = A->name.size();
    Out->target = A->target.data();
    Out->target_len = A->target.size();
    return ERAR_SUCCESS;
  });
}

// Moves past the entry whose header was just read. With Deliver set, its data
// is decoded, checked and handed to the callback. Without, the data is only
// sought over, even in a solid archive: the caller decodes whatever later
// entries need.
int tka_unrar_process(tka_archive *A, int Deliver) {
  return Guarded([&]() -> int {
    DataSet *Data = A->data;
    if (!Deliver) {
      // Listing mode is the path through ProcessFile that only seeks.
      int Mode = Data->OpenMode;
      Data->OpenMode = Mode == RAR_OM_LIST_INCSPLIT ? Mode : RAR_OM_LIST;
      int Code = RARProcessFileW((HANDLE)Data, RAR_SKIP, nullptr, nullptr);
      Data->OpenMode = Mode;
      return Code;
    }
    if (Data->OpenMode != RAR_OM_EXTRACT)
      return ERAR_UNKNOWN;
    return Decode(Data);
  });
}

// For the entry just read: 1 if the password is right, 0 if it is wrong, -1 if
// only decoding can tell.
int tka_unrar_check_password(tka_archive *A) {
  int Result = -1;
  Guarded([&]() -> int {
    DataSet *Data = A->data;
    Archive &Arc = Data->Arc;
    FileHeader &Hd = Arc.FileHead;
    if (Arc.Format != RARFMT50 || !Hd.Encrypted || !Hd.UsePswCheck ||
        Arc.BrokenHeader || !A->has_password)
      return 0;
    ComprDataIO DataIO;
    byte HashKey[SHA256_DIGEST_SIZE];
    byte PswCheck[SIZE_PSWCHECK];
    SecPassword Password = Data->Cmd.Password;
    if (!DataIO.SetEncryption(false, Hd.CryptMethod, &Password,
                              Hd.SaltSet ? Hd.Salt : nullptr, Hd.InitV,
                              Hd.Lg2Count, HashKey, PswCheck))
      return 0;
    Result = memcmp(Hd.PswCheck, PswCheck, SIZE_PSWCHECK) == 0 ? 1 : 0;
    cleandata(HashKey, sizeof(HashKey));
    return 0;
  });
  return Result;
}

// The target of a Unix symbolic link in a RAR 4 archive, which is stored as the
// entry's data and which UnRAR reads only when it creates the link. Leaves the
// handle where it was.
int tka_unrar_link_data(tka_archive *A, uint8_t *Buffer, size_t Capacity,
                        size_t *Length) {
  return Guarded([&]() -> int {
    DataSet *Data = A->data;
    Archive &Arc = Data->Arc;
    FileHeader &Hd = Arc.FileHead;
    *Length = 0;
    if (Arc.Format != RARFMT15 || Hd.RedirType != FSREDIR_UNIXSYMLINK ||
        Hd.Method != 0 || Hd.SplitBefore || Hd.SplitAfter || Hd.PackSize <= 0 ||
        (uint64_t)Hd.PackSize > Capacity)
      return ERAR_UNKNOWN_FORMAT;
    if (Hd.Encrypted && !Data->Cmd.Password.IsSet())
      return ERAR_MISSING_PASSWORD;

    int64 Saved = Arc.Tell();
    Arc.Seek(Arc.NextBlockPos - Hd.PackSize, SEEK_SET);
    ComprDataIO DataIO;
    DataIO.EnableShowProgress(false);
    DataIO.SetFiles(&Arc, nullptr);
    DataIO.SetPackedSizeToRead(Hd.PackSize);
    if (Hd.Encrypted) {
      byte HashKey[SHA256_DIGEST_SIZE];
      byte PswCheck[SIZE_PSWCHECK];
      DataIO.SetEncryption(false, Hd.CryptMethod, &Data->Cmd.Password,
                           Hd.SaltSet ? Hd.Salt : nullptr, Hd.InitV,
                           Hd.Lg2Count, HashKey, PswCheck);
    }
    int Read = DataIO.UnpRead(Buffer, (size_t)Hd.PackSize);
    Arc.Seek(Saved, SEEK_SET);
    if (Read != Hd.PackSize)
      return ERAR_BAD_DATA;

    size_t Size = (size_t)Min((uint64)Read, (uint64)Max(Hd.UnpSize, 0));
    size_t Used = 0;
    while (Used < Size && Buffer[Used] != 0)
      Used++;
    DataIO.UnpHash.Init(Hd.FileHash.Type, 1);
    DataIO.UnpHash.Update(Buffer, Used);
    if (!DataIO.UnpHash.Cmp(&Hd.FileHash,
                            Hd.UseHashKey ? Hd.HashKey : nullptr))
      return ERAR_BAD_DATA;
    *Length = Used;
    return ERAR_SUCCESS;
  });
}

// The stored bytes of a RAR 4 entry's name, which UnRAR keeps only converted.
// Returns how many there are, or 0 if they cannot be had: another format, or
// encrypted headers.
size_t tka_unrar_raw_name(tka_archive *A, uint8_t *Buffer, size_t Capacity) {
  size_t Result = 0;
  Guarded([&]() -> int {
    Archive &Arc = A->data->Arc;
    if (Arc.Format != RARFMT15 || Arc.Encrypted)
      return 0;
    int64 Saved = Arc.Tell();
    byte Head[32];
    Arc.Seek(Arc.CurBlockPos, SEEK_SET);
    if (Arc.Read(Head, sizeof(Head)) == (int)sizeof(Head)) {
      uint Flags = Head[3] | (Head[4] << 8);
      size_t HeadSize = Head[5] | (Head[6] << 8);
      size_t NameSize = Head[26] | (Head[27] << 8);
      size_t Offset = sizeof(Head) + ((Flags & LHD_LARGE) != 0 ? 8 : 0);
      if (NameSize > 0 && NameSize <= Capacity &&
          Offset + NameSize <= HeadSize) {
        Arc.Seek(Arc.CurBlockPos + Offset, SEEK_SET);
        if (Arc.Read(Buffer, NameSize) == (int)NameSize)
          Result = NameSize;
      }
    }
    Arc.Seek(Saved, SEEK_SET);
    return 0;
  });
  return Result;
}

// The name of the first volume of the set that Path belongs to, or of the one
// after Path. Returns the length, or 0 if it does not fit.
size_t tka_unrar_volume_name(const uint32_t *Path, size_t Length, int First,
                             int NewNumbering, uint32_t *Out, size_t Capacity) {
  size_t Result = 0;
  auto Make = [&]() -> int {
    std::wstring Name = FromUnits(Path, Length);
    std::wstring Made = Name;
    if (First != 0)
      VolNameToFirstName(Name, Made, NewNumbering != 0);
    else
      NextVolumeName(Made, NewNumbering == 0);
    if (Made.size() <= Capacity) {
      for (size_t I = 0; I < Made.size(); I++)
        Out[I] = (uint32_t)Made[I];
      Result = Made.size();
    }
    return 0;
  };
  // Looking for the first volume reads files, and so uses UnRAR's globals.
  // The next name is made from this one alone.
  if (First != 0) {
    Guarded(Make);
  } else {
    try {
      Make();
    } catch (...) {
      Result = 0;
    }
  }
  return Result;
}

}  // extern "C"

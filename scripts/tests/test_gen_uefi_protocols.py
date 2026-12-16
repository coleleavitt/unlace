import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import gen_uefi_protocols as g  # noqa: E402

HEADER = """\
typedef struct _EFI_FOO_PROTOCOL EFI_FOO_PROTOCOL;
typedef struct _EFI_BAR_PROTOCOL EFI_BAR_PROTOCOL;
typedef struct _EFI_BAR_PROTOCOL *PEFI_BAR_PROTOCOL;
typedef CHAR16 *EFI_STRING;
struct _EFI_BAR_PROTOCOL { UINT64 Revision; };
struct _EFI_FOO_PROTOCOL {
  EFI_STRING         Name;
  PEFI_BAR_PROTOCOL  Bar;
  UINT32             Count;
};
extern EFI_GUID gEfiFooProtocolGuid;
"""


class PointerTypedefs(unittest.TestCase):
    def test_a_pointer_typedef_keeps_its_pointee(self):
        with tempfile.TemporaryDirectory() as root:
            protocol = Path(root) / "MdePkg/Include/Protocol"
            protocol.mkdir(parents=True)
            (Path(root) / "MdeModulePkg/Include").mkdir(parents=True)
            (protocol / "Foo.h").write_text(HEADER)
            emitter = g.Emitter(g.Headers(Path(root)))
            self.assertEqual(emitter.struct("EFI_FOO_PROTOCOL"), "whole")
            fields = dict(dict(emitter.order)["EFI_FOO_PROTOCOL"])
            self.assertEqual(fields["Name"], "CHAR16*")
            self.assertEqual(fields["Bar"], "EFI_BAR_PROTOCOL*")
            self.assertEqual(fields["Count"], "UINT32")


if __name__ == "__main__":
    unittest.main()

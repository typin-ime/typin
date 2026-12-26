"""RIME 注音・臺灣正體：載入 librime，每一題開一個新的輸入階段。

用法：python rime.py <rime.dll 或 librime.so> <方案與詞庫資料夾> <空的使用者資料夾> typing.tsv > rime.tsv
"""

import ctypes as c
import os
import sys


class Traits(c.Structure):
    _fields_ = [("data_size", c.c_int)] + [(n, c.c_char_p) for n in (
        "shared_data_dir", "user_data_dir", "distribution_name", "distribution_code_name",
        "distribution_version", "app_name")] + [("modules", c.POINTER(c.c_char_p)), ("min_log_level", c.c_int)] + [
        (n, c.c_char_p) for n in ("log_dir", "prebuilt_data_dir", "staging_dir")]


class Commit(c.Structure):
    _fields_ = [("data_size", c.c_int), ("text", c.c_char_p)]


RETURN = 0xFF0D
SCHEMA = b"bopomofo_tw"


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    library, shared, user, typing = sys.argv[1:5]
    rime = c.CDLL(os.path.abspath(library))
    session_id = c.c_size_t
    rime.RimeCreateSession.restype = session_id
    rime.RimeDestroySession.argtypes = [session_id]
    rime.RimeSelectSchema.argtypes = [session_id, c.c_char_p]
    rime.RimeProcessKey.argtypes = [session_id, c.c_int, c.c_int]
    rime.RimeGetCommit.argtypes = [session_id, c.POINTER(Commit)]

    # 關掉使用者詞典，前面的題目才不會影響後面的題目。
    with open(os.path.join(user, "bopomofo_tw.custom.yaml"), "w", encoding="utf-8", newline="\n") as f:
        f.write("patch:\n  translator/enable_user_dict: false\n")
    with open(os.path.join(user, "default.custom.yaml"), "w", encoding="utf-8", newline="\n") as f:
        f.write("patch:\n  schema_list:\n    - schema: bopomofo_tw\n")
    traits = Traits(
        shared_data_dir=os.path.abspath(shared).encode(), user_data_dir=os.path.abspath(user).encode(),
        distribution_name=b"comparison", distribution_code_name=b"comparison", distribution_version=b"1",
        app_name=b"rime.comparison", min_log_level=2, log_dir=b"")
    traits.data_size = c.sizeof(Traits) - c.sizeof(c.c_int)
    rime.RimeSetup(c.byref(traits))
    rime.RimeInitialize(c.byref(traits))
    if rime.RimeStartMaintenance(1):
        rime.RimeJoinMaintenanceThread()

    def sent(session):
        commit = Commit()
        commit.data_size = c.sizeof(Commit) - c.sizeof(c.c_int)
        if not rime.RimeGetCommit(session, c.byref(commit)):
            return ""
        text = commit.text.decode()
        rime.RimeFreeCommit(c.byref(commit))
        return text

    def type_keys(session, keys):
        text = ""
        for key in [*map(ord, keys), RETURN]:
            rime.RimeProcessKey(session, key, 0)
            text += sent(session)
        return text

    with open(typing, encoding="utf-8") as f:
        for line in f:
            id, mode, before, keys = line.rstrip("\n").split("\t")
            session = rime.RimeCreateSession()
            if not session or not rime.RimeSelectSchema(session, SCHEMA):
                sys.exit("無法選用注音方案")
            first = type_keys(session, before) if mode == "after" else ""
            print(id, mode, first, type_keys(session, keys), sep="\t")
            rime.RimeDestroySession(session)
    rime.RimeFinalize()


if __name__ == "__main__":
    main()

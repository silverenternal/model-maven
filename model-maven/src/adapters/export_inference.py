"""Verify a checkpoint export on an explicitly shared snapshot."""
from __future__ import annotations

import argparse
from contextlib import redirect_stdout
import json
import math
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SUITE = ROOT / "inference"
SCHEMA = "model-maven-inference-v1"


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def contract(value, torch):
    if isinstance(value, torch.Tensor):
        return {"kind": "tensor", "shape": list(value.shape), "dtype": str(value.dtype)}
    if isinstance(value, dict):
        return {key: contract(item, torch) for key, item in value.items()}
    if isinstance(value, (tuple, list)):
        return {"kind": type(value).__name__, "items": [contract(item, torch) for item in value]}
    return {"kind": type(value).__name__}


def snapshot_output(value, torch):
    if isinstance(value, torch.Tensor):
        if not torch.isfinite(value).all().item():
            raise ValueError("inference output contains non-finite values")
        return value.detach().cpu().clone().contiguous()
    if isinstance(value, dict):
        return {key: snapshot_output(item, torch) for key, item in value.items()}
    if isinstance(value, (tuple, list)):
        return type(value)(snapshot_output(item, torch) for item in value)
    return value


def finite_tolerance(value):
    parsed = float(value)
    if not math.isfinite(parsed) or not 0 <= parsed <= 1:
        raise argparse.ArgumentTypeError("tolerance must be between zero and one")
    return parsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", type=Path, help="create a suite from a sample selected for sharing")
    parser.add_argument("--input-sha256", help="digest of the explicitly selected snapshot")
    parser.add_argument("--atol", type=finite_tolerance, default=1e-6)
    parser.add_argument("--rtol", type=finite_tolerance, default=1e-5)
    cli = parser.parse_args()
    import torch
    from model_maven_worker.tensor_inputs import snapshot
    with redirect_stdout(sys.stderr):
        from restore_model import manifest, model, sha256_path

    checkpoint = manifest["checkpoint"]["sha256"]
    manifest_hash = sha256_path(ROOT / "manifest.json")
    if cli.record:
        payload = snapshot.read_file(cli.record)
        input_digest = cli.input_sha256
        tolerances = {"atol": cli.atol, "rtol": cli.rtol}
    else:
        suite = json.loads((SUITE / "contract.json").read_text(encoding="utf-8"))
        if (suite.get("schema") != SCHEMA or suite.get("checkpoint_sha256") != checkpoint
                or suite.get("manifest_sha256") != manifest_hash):
            raise ValueError("inference contract belongs to another checkpoint or export")
        payload = snapshot.read_file(SUITE / "input.json")
        input_digest = suite["input_digest"]
        tolerances = {key: finite_tolerance(suite["tolerances"][key]) for key in ("rtol", "atol")}
    args, kwargs = snapshot.restore(payload, torch, expected_digest=input_digest)
    input_contract = {"args": contract(args, torch), "kwargs": contract(kwargs, torch)}
    with redirect_stdout(sys.stderr), torch.no_grad():
        result = snapshot_output(model(*args, **kwargs), torch)
    output_contract = contract(result, torch)
    if cli.record:
        if SUITE.exists():
            raise FileExistsError("This export already has an inference suite")
        expected = snapshot.encode((result,), {}, torch)
        expected_digest = json.loads(expected)["digest"]
        document = {
            "schema": SCHEMA, "input_digest": input_digest, "output_digest": expected_digest,
            "checkpoint_sha256": checkpoint, "manifest_sha256": manifest_hash,
            "input": input_contract, "output": output_contract, "tolerances": tolerances,
            "entrypoint": "python verify_inference.py",
        }
        stage = Path(tempfile.mkdtemp(prefix=".inference-", dir=ROOT))
        try:
            snapshot.write_new(stage / "input.json", payload)
            snapshot.write_new(stage / "expected.json", expected)
            write_json(stage / "contract.json", document)
            stage.rename(SUITE)
        finally:
            if stage.exists():
                shutil.rmtree(stage)
    else:
        if input_contract != suite["input"] or output_contract != suite["output"]:
            raise ValueError("inference input or output shape, dtype, or structure differs")
        expected, _ = snapshot.restore(snapshot.read_file(SUITE / "expected.json"), torch,
                                       expected_digest=suite["output_digest"])
        torch.testing.assert_close(result, expected[0], **tolerances)
    print(json.dumps({
        "status": "recorded" if cli.record else "passed",
        "input_digest": input_digest, "checkpoint": checkpoint,
        "input": input_contract, "output": output_contract, "tolerances": tolerances,
    }))


if __name__ == "__main__":
    try:
        main()
    except (AssertionError, ImportError, OSError, RuntimeError, ValueError, SystemExit) as error:
        if type(error) is SystemExit and error.code in (0, None):
            raise
        print(json.dumps({"status": "failed", "diagnostic": str(error)}))
        raise SystemExit(1) from None

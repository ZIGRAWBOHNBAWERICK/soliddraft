"""Check the P1 QIF/CSV pair using an installed copy of the DMSC QIF 3.0 XSDs.

Generate the pair with SOLIDDRAFT_QIF_PROOF_DIR=<directory> cargo test --locked
-p soliddraft-model --lib p1_inspection_qif_exports_requirements_without_inventing_results.
Then run: python3 crates/soliddraft-exchange/tests/check-qif.py <directory> <QIFDocument.xsd>

Use the QIFApplications/QIFDocument.xsd entry point from the DMSC standard download:
https://qifstandards.org/download/. The QIF Community's pinned originals are also at
https://github.com/QualityInformationFramework/qif-community/tree/64268c175a3058d09db29c14869b94b781518709/bindings/CPP-Kramer/schema
(restore the .xsd names and QIFApplications/QIFLibrary layout specified by the includes).
Set XML_CATALOG_FILES if the schema imports the W3C XML Signature XSD by URL;
the catalog must resolve that URL to a local copy. Validation never uses the network.

python3 crates/soliddraft-exchange/tests/check-qif.py --fetch-schema <directory> downloads
those pinned originals and the W3C XML Signature XSD, checks each file's SHA-256, lays
them out and writes <directory>/catalog.xml. A schema under <directory>/QIFApplications
is then read with that catalog unless XML_CATALOG_FILES is set.
"""

import argparse
import csv
from decimal import Decimal
import hashlib
import json
import os
from pathlib import Path
import subprocess
import urllib.request
import xml.etree.ElementTree as ET


NS = {"": "http://qifstandards.org/xsd/qif3"}
PRECEDENCE = ["PRIMARY", "SECONDARY", "TERTIARY"]
MATERIAL = {"regardless": "NONE", "maximum": "MAXIMUM", "least": "LEAST"}
KINDS = {
    "diameter": "Diameter",
    "radius": "Radius",
    "slot_radius": "Radius",
    "slot_width": "Width",
    "slot_length": "Length",
    "distance": "Length",
    "surface_finish": "SurfaceTexture",
    "position": "Position",
    "flatness": "Flatness",
    "perpendicularity": "Perpendicularity",
}


SCHEMA_URL = (
    "https://raw.githubusercontent.com/QualityInformationFramework/qif-community/"
    "64268c175a3058d09db29c14869b94b781518709/bindings/CPP-Kramer/schema/{}.xsdOrig"
)
# Each QIF 3.0 schema file: the directory its includes expect and the SHA-256 of the original.
SCHEMA_FILES = {
    "Auxiliary": ("QIFLibrary", "150a36ecb3c65a9445abce9bef3a64177676ffc06e86bdbda07ed6d20b59b174"),
    "Characteristics": ("QIFLibrary", "b1ae69690beb595684ae3e0331d3f6620528149ce78301c4b9e457aad555424c"),
    "Expressions": ("QIFLibrary", "80943086f5016aa0de39413cbe88ad43f339e5a2f6b1a6d4ef66b827df26b2e9"),
    "Features": ("QIFLibrary", "56e3b158520c2a10ec30f95431ef2c8f575f4fccb5cd587d8eccc64419cf4f7c"),
    "GenericExpressions": ("QIFLibrary", "b7f66b79ec023acca8620a56ea5d236289711cd48392484295dfa6e82ca5b309"),
    "Geometry": ("QIFLibrary", "9bd36632c905d30db98873c710c461563ae424c7b51fc9afbbdf9ccbfc842bb3"),
    "IntermediatesPMI": ("QIFLibrary", "e87a0ba98a26805740b0994e61934084459187865cf19b4da52a36a4d37d24b1"),
    "Primitives": ("QIFLibrary", "86b7b41d39513e35db0450a1ad87cecc7cdf5e8e96c2a4ff7d3a5bb13f92e34c"),
    "PrimitivesPD": ("QIFLibrary", "deb51dcce67aff6132b25a0c662395f6923f9798e5db7db55a092fc31f5e6550"),
    "PrimitivesPMI": ("QIFLibrary", "fb769a42b798d7406b4cf4731d82103f8a5239fcb11742b489b8dbdd2d6c2ee7"),
    "QIFDocument": ("QIFApplications", "eb39d286eb88011c8e9552632b4a5a895a29674f1275111c80204525979f3207"),
    "QIFMeasurementResources": ("QIFApplications", "dd90810ac9bc63a07c94c07264e64f8da2d4677aeb6b28ae0274413624c50d8c"),
    "QIFPlan": ("QIFApplications", "c74dd143903f00fba72991fb7221b103b45fd5dd90d9100cd86a8ca70fced347"),
    "QIFProduct": ("QIFApplications", "cfaf1440190e6d96f5d0057f6bae698fefc89fa1d2e05063cc519fe1eef18bee"),
    "QIFResults": ("QIFApplications", "edf41446f5e13782393ee777774369049af604d2a9e956391d421481e752f8c8"),
    "QIFRules": ("QIFApplications", "c23ac9be0c97372907b33b2c0c5343d8ea99ee5b5577f4f00a069743a49c6582"),
    "QIFStatistics": ("QIFApplications", "b69648bde41e398432fec86ce542d6a51cdff7a5b03a518db4b057eaa6ccf537"),
    "Statistics": ("QIFLibrary", "b06e945adc9014f33a237689689266dfb21017f5dd0038ea3b5009634d125689"),
    "Topology": ("QIFLibrary", "14ebba816c899e499644e6700c0bcf8e3c1ee8116a8f731f0dc0bd3871473c74"),
    "Traceability": ("QIFLibrary", "ec7c0131aeffdd423567fc2b0f8d5a113e7a219fbe363101c6d329731f2a0f5b"),
    "Units": ("QIFLibrary", "8d803747ec896032c89b3cd1a0d9239acacd49f88f4e6d06770beb2e5054bf0f"),
    "Visualization": ("QIFLibrary", "df1d637b95ec8ccd62afb38fda1209c6e49e34d049ff24f11c85900b7b3b6d41"),
}
XMLDSIG_URL = "http://www.w3.org/TR/2002/REC-xmldsig-core-20020212/xmldsig-core-schema.xsd"
XMLDSIG_SHA256 = "35cf8197da812c85e40d57891b35c94187569ed474a2dac813ce5090dafcd35c"


def download(url, sha256):
    request = urllib.request.Request(url, headers={"User-Agent": "soliddraft-ci"})
    with urllib.request.urlopen(request, timeout=60) as response:
        data = response.read()
    assert hashlib.sha256(data).hexdigest() == sha256, f"{url} does not have the pinned SHA-256"
    return data


def fetch_schema(root):
    for name, (directory, sha256) in SCHEMA_FILES.items():
        (root / directory).mkdir(parents=True, exist_ok=True)
        (root / directory / f"{name}.xsd").write_bytes(download(SCHEMA_URL.format(name), sha256))
    (root / "QIFLibrary" / "xmldsig-core-schema.xsd").write_bytes(download(XMLDSIG_URL, XMLDSIG_SHA256))
    (root / "catalog.xml").write_text(
        '<?xml version="1.0"?>\n'
        '<catalog xmlns="urn:oasis:names:tc:entity:xmlns:xml:catalog">\n'
        f'  <uri name="{XMLDSIG_URL}" uri="QIFLibrary/xmldsig-core-schema.xsd"/>\n'
        f'  <system systemId="{XMLDSIG_URL}" uri="QIFLibrary/xmldsig-core-schema.xsd"/>\n'
        "</catalog>\n",
        encoding="utf-8",
    )
    print(f"QIF 3.0 schema in {root / 'QIFApplications' / 'QIFDocument.xsd'}")


def validate(qif, schema):
    env = dict(os.environ)
    catalog = schema.resolve().parent.parent / "catalog.xml"
    if "XML_CATALOG_FILES" not in env and catalog.exists():
        env["XML_CATALOG_FILES"] = str(catalog)
    subprocess.run(["xmllint", "--nonet", "--noout", "--schema", schema, qif], check=True, env=env)


def children(node, path):
    return node.findall(path, NS)


def one(node, path):
    matches = children(node, path)
    assert len(matches) == 1, (node.tag, path, len(matches))
    return matches[0]


def text(node, path):
    return one(node, path).text


def attribute(node, name):
    return one(node, f"Attributes/AttributeStr[@name='{name}']").attrib["value"]


def ids(node, path):
    return [entry.text for entry in children(node, f"{path}/Id")]


def qif_tag(node):
    return node.tag.split("}", 1)[1]


def check(xml, csv_path):
    root = ET.parse(xml).getroot()
    with csv_path.open(encoding="utf-8", newline="") as file:
        rows = list(csv.DictReader(file))
    assert rows and all(not row["actual"] and not row["disposition"] for row in rows)
    assert root.tag == "{" + NS[""] + "}QIFDocument"
    assert not children(root, "Results") and not children(root, "Plan")
    indexed = {element.attrib["id"]: element for element in root.iter() if "id" in element.attrib}
    assert len(indexed) == sum("id" in element.attrib for element in root.iter())
    assert int(root.attrib["idMax"]) == max(map(int, indexed))
    for element in root.iter():
        if "n" in element.attrib:
            assert int(element.attrib["n"]) == len(element), element.tag

    part = indexed[text(root, "Product/RootPart/Id")]
    assert qif_tag(part) == "Part"
    assert text(part, "ModelNumber") == rows[0]["part"]
    assert text(part, "Version") == rows[0]["revision"]
    assert attribute(root, "SolidDraft.Material") == rows[0]["material"]
    assert attribute(root, "SolidDraft.GeneralTolerance") == rows[0]["general_tolerance"]
    formal = indexed[text(root, "Characteristics/FormalStandardId")]
    assert text(formal, "Organization/StandardsOrganizationEnum") == "ISO"
    assert (text(formal, "Designator"), text(formal, "Year")) == ("1101", "2017")
    linear = "FileUnits/PrimaryUnits/LinearUnit"
    primary = text(root, f"{linear}/UnitName")
    units = {
        text(node, "UnitName"): Decimal(text(node, "UnitConversion/Factor"))
        for node in children(root, linear) + children(root, "FileUnits/OtherUnits/LinearUnit")
        if text(node, "SIUnitName") == "meter"
    }
    assert primary == "mm" and units == {"mm": Decimal("0.001"), "µm": Decimal("0.000001")}

    face_ids = set(ids(part, "FeatureNominalIds"))
    assert face_ids == {f.attrib["id"] for f in one(root, "Features/FeatureNominals")}

    def faces(node):
        result = []
        for feature_id in ids(node, "FeatureNominalIds"):
            assert feature_id in face_ids
            feature = indexed[feature_id]
            assert qif_tag(feature) == "OtherShapeFeatureNominal"
            assert qif_tag(indexed[text(feature, "FeatureDefinitionId")]) == "OtherShapeFeatureDefinition"
            result.append(json.loads(attribute(feature, "SolidDraft.FaceRefs")))
        return result

    def value(node, path, expected, unit):
        scalar = one(node, path)
        assert scalar.attrib.get("linearUnit", primary) == unit
        assert Decimal(scalar.text) == Decimal(expected), (path, scalar.text, expected)

    datum_ids = ids(part, "DatumDefinitionIds")
    nominal_ids = ids(part, "CharacteristicNominalIds")
    frame_ids = set(ids(part, "DatumReferenceFrameIds"))
    assert set(nominal_ids) == {c.attrib["id"] for c in one(root, "Characteristics/CharacteristicNominals")}
    assert frame_ids == {f.attrib["id"] for f in one(root, "DatumReferenceFrames")}
    datums = {text(indexed[i], "DatumLabel"): indexed[i] for i in datum_ids}
    by_source = {attribute(indexed[i], "SolidDraft.CharacteristicId"): indexed[i] for i in nominal_ids + datum_ids}
    assert len(by_source) == len(nominal_ids) + len(datum_ids)
    assert set(by_source) == {row["characteristic_id"] for row in rows if row["kind"] != "note"}
    items = {text(item, "CharacteristicDesignator/Designator"): item for item in one(root, "Characteristics/CharacteristicItems")}
    assert set(items) == {row["characteristic_id"] for row in rows if row["applicability"] == "inspect"}
    assert len(items) == len(one(root, "Characteristics/CharacteristicItems"))

    positions = []
    for row in rows:
        kind = row["kind"]
        if kind == "note":
            continue
        key = row["characteristic_id"]
        nominal = by_source[key]
        expected_faces = json.loads(row["face_refs"])
        if row["locating_datum"]:
            label = row["locating_datum"]
            assert attribute(nominal, "SolidDraft.LocatingDatum") == label
            expected_faces += [face for face in faces(datums[label]) if face not in expected_faces]
        assert faces(nominal) == expected_faces, key
        if kind == "datum":
            assert qif_tag(nominal) == "DatumDefinition"
            continue
        target_tag = KINDS[kind] + "Characteristic"
        assert qif_tag(nominal) == target_tag + "Nominal"
        definition = indexed[text(nominal, "CharacteristicDefinitionId")]
        assert qif_tag(definition) == target_tag + "Definition"
        assert text(definition, "Description") == row["pmi_callout"]
        if key in items:
            item = items[key]
            assert qif_tag(item) == target_tag + "Item"
            assert indexed[text(item, "CharacteristicNominalId")] is nominal
            linked_features = [indexed[i] for i in ids(item, "FeatureItemIds")]
            assert all(qif_tag(f) == "OtherShapeFeatureItem" for f in linked_features)
            assert [text(f, "FeatureNominalId") for f in linked_features] == ids(nominal, "FeatureNominalIds")
        if row["nominal"]:
            value(nominal, "TargetValue", row["nominal"], row["unit"])
        else:
            assert not children(nominal, "TargetValue"), key
        if row["lower_limit"]:
            value(definition, "Tolerance/MinValue", row["lower_limit"], row["unit"])
            value(definition, "Tolerance/MaxValue", row["upper_limit"], row["unit"])
            assert text(definition, "Tolerance/DefinedAsLimit") == "true"
        elif kind == "surface_finish":
            value(definition, "RoughnessAverage", row["upper_limit"], row["unit"])
        elif kind in ("position", "flatness", "perpendicularity"):
            value(definition, "ToleranceValue", row["upper_limit"], row["unit"])
            if kind == "position":
                positions.append(row)
                one(definition, "ZoneShape/DiametricalZone")
            ordered = json.loads(row["datum_order"])
            if ordered:
                frame_id = text(definition, "DatumReferenceFrameId")
                assert frame_id in frame_ids
                frame = children(indexed[frame_id], "Datums/Datum")
                assert len(frame) == len(ordered)
                for precedence, datum, ref in zip(PRECEDENCE, frame, ordered):
                    resolved = indexed[text(datum, "SimpleDatum/DatumDefinitionId")]
                    assert resolved is datums[ref["letter"]]
                    assert text(datum, "Precedence/PrecedenceEnum") == precedence
                    assert text(datum, "SimpleDatum/MaterialModifier") == MATERIAL[ref.get("material", "regardless")]
            else:
                assert not children(definition, "DatumReferenceFrameId")
        else:
            assert not children(definition, "Tolerance"), key
        if row["fit_class"]:
            fit = one(definition, "LimitsAndFitsSpecification")
            assert fit.attrib["zoneVariance"] == "HOLE"
            assert text(fit, "FormVariance") + text(fit, "Grade") == row["fit_class"]
        if row["tolerance"] == "basic":
            assert text(definition, "DimensionType") == "BASIC_OR_TED" and key not in items

    holes = [row for row in positions if row["pmi_item"] == "Hole position"]
    assert {row["member"] for row in holes} == {"1", "2", "3", "4"} and len(holes) == 4
    assert len({tuple(ids(by_source[row["characteristic_id"]], "FeatureNominalIds")) for row in holes}) == 4
    assert [row["upper_limit"] for row in positions if row["pmi_item"] == "Bore position"] == ["0.05"]
    print(f"Resolved {len(by_source)} P1 CSV IDs, {len(items)} inspection items and {len(positions)} position controls")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--fetch-schema", type=Path, metavar="DIRECTORY")
    parser.add_argument("proof_dir", type=Path, nargs="?")
    parser.add_argument("schema", type=Path, nargs="?")
    args = parser.parse_args()
    if args.fetch_schema:
        fetch_schema(args.fetch_schema)
    elif args.proof_dir and args.schema:
        qif = args.proof_dir / "p1.qif"
        validate(qif, args.schema)
        check(qif, args.proof_dir / "p1.csv")
    else:
        parser.error("give a proof directory and a schema, or --fetch-schema")

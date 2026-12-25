# QIF 3.0 schema

`check-qif.py` validates SolidDraft's QIF export against these files. They are kept here so
that no check depends on a schema server. They are unchanged copies.

- The 22 QIF schema files: the `.xsdOrig` originals at
  <https://github.com/QualityInformationFramework/qif-community/tree/64268c175a3058d09db29c14869b94b781518709/bindings/CPP-Kramer/schema>,
  renamed to `.xsd` and laid out as their includes expect. Boost Software License 1.0
  (`LICENSE-QIF.md`).
- `QIFLibrary/xmldsig-core-schema.xsd`: the W3C XML Signature schema from
  <http://www.w3.org/TR/2002/REC-xmldsig-core-20020212/xmldsig-core-schema.xsd>. W3C software
  license (`LICENSE-W3C.md`).

`catalog.xml` points the schema's import of the W3C file at the local copy.

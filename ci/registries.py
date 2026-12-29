"""Read a list that is kept in one file for each entry."""
import tomllib


class RegistryError(ValueError):
    """The files do not make one list."""


def fragments(root, directory, suffix):
    return [(path.relative_to(root).as_posix(), path.read_text())
            for path in sorted((root / directory).glob(f'*{suffix}')) if path.is_file()]


def ownership(root):
    entries = fragments(root, 'ci/ownership', '.toml')
    if not entries:
        raise RegistryError('ci/ownership: no ownership fragments')
    areas = []
    names = set()
    for path, text in entries:
        for area in tomllib.loads(text)['areas']:
            name = area['name']
            if name in names:
                raise RegistryError(f'{path}: duplicate area {name}')
            names.add(name)
            areas.append(area)
    return areas

from dataclasses import dataclass
from typing import Literal

type Verdict = Literal["regression", "improvement", "unchanged"]


@dataclass(frozen=True, slots=True)
class Variant:
    label: str
    binary: str
    commit: str = ""
    feature: str = ""


@dataclass(frozen=True, slots=True)
class Sample:
    wall: float
    cpu: float
    rss: int
    instructions: float | None = None


@dataclass(frozen=True, slots=True)
class Measurement:
    command: str
    samples: list[list[Sample]]
    label: str = ""
    fork: bool = False


@dataclass(frozen=True, slots=True)
class Summary:
    median: float
    min: float
    max: float
    samples: int


@dataclass(frozen=True, slots=True)
class Metric:
    summary: Summary
    verdict: Verdict


@dataclass(frozen=True, slots=True)
class Comparison:
    wall: Metric
    cpu: Metric
    rss: Metric
    instructions: Summary | None


@dataclass(frozen=True, slots=True)
class VariantSummary:
    wall: Summary
    cpu: Summary
    rss: Summary

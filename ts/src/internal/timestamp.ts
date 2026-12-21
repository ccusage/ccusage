function parseTwoDigits(value: string, offset: number): number {
	return (value.charCodeAt(offset) - 48) * 10 + value.charCodeAt(offset + 1) - 48;
}

function parseFourDigits(value: string, offset: number): number {
	return (
		(value.charCodeAt(offset) - 48) * 1000 +
		(value.charCodeAt(offset + 1) - 48) * 100 +
		(value.charCodeAt(offset + 2) - 48) * 10 +
		(value.charCodeAt(offset + 3) - 48)
	);
}

function hasAsciiDigits(value: string, start: number, end: number): boolean {
	for (let index = start; index < end; index++) {
		const code = value.charCodeAt(index);
		if (code < 48 || code > 57) {
			return false;
		}
	}
	return true;
}

function daysInMonth(year: number, month: number): number {
	switch (month) {
		case 1:
		case 3:
		case 5:
		case 7:
		case 8:
		case 10:
		case 12:
			return 31;
		case 4:
		case 6:
		case 9:
		case 11:
			return 30;
		case 2:
			return year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0) ? 29 : 28;
		default:
			return 0;
	}
}

export function parseTsTimestamp(value: string): number | undefined {
	const length = value.length;
	const utc = length === 20 || length === 24;
	const millis = length === 24 || length === 29;
	if (utc ? value.charCodeAt(length - 1) !== 90 : length !== 25 && length !== 29) return undefined;
	if (
		value.charCodeAt(4) !== 45 ||
		value.charCodeAt(7) !== 45 ||
		value.charCodeAt(10) !== 84 ||
		value.charCodeAt(13) !== 58 ||
		value.charCodeAt(16) !== 58 ||
		(millis && value.charCodeAt(19) !== 46) ||
		!hasAsciiDigits(value, 0, 4) ||
		!hasAsciiDigits(value, 5, 7) ||
		!hasAsciiDigits(value, 8, 10) ||
		!hasAsciiDigits(value, 11, 13) ||
		!hasAsciiDigits(value, 14, 16) ||
		!hasAsciiDigits(value, 17, 19) ||
		(millis && !hasAsciiDigits(value, 20, 23))
	) {
		return undefined;
	}

	const year = parseFourDigits(value, 0);
	const month = parseTwoDigits(value, 5);
	const day = parseTwoDigits(value, 8);
	const hour = parseTwoDigits(value, 11);
	const minute = parseTwoDigits(value, 14);
	const second = parseTwoDigits(value, 17);
	const millisecond = millis
		? (value.charCodeAt(20) - 48) * 100 +
			(value.charCodeAt(21) - 48) * 10 +
			(value.charCodeAt(22) - 48)
		: 0;
	if (
		month < 1 ||
		month > 12 ||
		day < 1 ||
		day > daysInMonth(year, month) ||
		hour > 23 ||
		minute > 59 ||
		second > 59 ||
		millisecond > 999
	) {
		return undefined;
	}

	let offset = 0;
	if (!utc) {
		const i = length - 6;
		const sign = value.charCodeAt(i);
		if (
			(sign !== 43 && sign !== 45) ||
			value.charCodeAt(i + 3) !== 58 ||
			!hasAsciiDigits(value, i + 1, i + 3) ||
			!hasAsciiDigits(value, i + 4, i + 6)
		)
			return undefined;
		const hours = parseTwoDigits(value, i + 1);
		const minutes = parseTwoDigits(value, i + 4);
		if (hours > 23 || minutes > 59) return undefined;
		offset = (hours * 60 + minutes) * (sign === 43 ? 60_000 : -60_000);
	}
	// Date.UTC interprets 00–99 as 1900–1999.
	if (year < 100) return Date.parse(value);
	return Date.UTC(year, month - 1, day, hour, minute, second, millisecond) - offset;
}

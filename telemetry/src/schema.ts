import { type } from 'arktype';

export const count = type('0 <= number.integer <= 9007199254740991');
export const calendarDate = type('string.date.iso.date');
export const timestamp = type('string.date.iso').and(
	/^\d{4}-\d{2}-\d{2}T(?:[01]\d|2[0-3]):[0-5]\d(?::[0-5]\d(?:\.\d+)?)?(?:Z|[+-](?:[01]\d|2[0-3]):[0-5]\d)$/,
);

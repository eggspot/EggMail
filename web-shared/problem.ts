export interface FieldError {
  field: string;
  message: string;
}

export interface Problem {
  type?: string;
  title?: string;
  status: number;
  detail?: string;
  code?: string;
  request_id?: string;
  reason?: string;
  errors?: FieldError[];
  [extra: string]: unknown;
}

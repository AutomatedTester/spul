import { Type } from 'class-transformer';
import { ArrayMinSize, ArrayUnique, IsArray, IsEmail, IsEnum, IsInt, IsPositive, Matches, Max, Min, ValidateNested } from 'class-validator';
import { MAX_INT, Reason } from '../entities/return.entity.js';

export class ReturnItemDto {
  // Postgres keeps no NUL in a text.
  @Matches(/^[^\0]+$/)
  sku: string;

  @IsInt()
  @Min(1)
  @Max(99)
  quantity: number;
}

export class CreateReturnDto {
  @IsInt()
  @IsPositive()
  @Max(MAX_INT)
  order: number;

  @IsEmail()
  email: string;

  @IsEnum(Reason)
  reason: Reason;

  @IsArray()
  @ArrayMinSize(1)
  @ArrayUnique((item: ReturnItemDto) => item.sku, { message: 'each product can be listed once' })
  @ValidateNested({ each: true })
  @Type(() => ReturnItemDto)
  items: ReturnItemDto[];
}

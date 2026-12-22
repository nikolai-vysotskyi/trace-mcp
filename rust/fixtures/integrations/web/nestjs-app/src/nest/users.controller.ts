import { Controller, Get, Post } from '@nestjs/common';

@Controller('users')
export class UsersController {
  constructor(private usersService: UsersService) {}

  @Get()
  findAll() {
    return this.usersService.findAll();
  }

  @Get(':id')
  findOne(id: string) {
    return this.usersService.findOne(id);
  }

  @Post()
  create() {
    return this.usersService.create();
  }
}

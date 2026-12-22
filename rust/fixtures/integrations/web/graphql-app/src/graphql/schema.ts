import { gql } from '@apollo/client';

export const typeDefs = gql`
  type Query {
    user(id: ID!): User
    users: [User!]!
  }
`;

const resolvers = {
  Query: {
    user: (parent, args, ctx) => ctx.user(args.id),
    users: async (parent, args, ctx) => ctx.users(),
  },
};

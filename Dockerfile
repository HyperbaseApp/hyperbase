FROM rust:1.82 AS build
WORKDIR /app
COPY . .
RUN cargo build --release

FROM gcr.io/distroless/cc-debian12
WORKDIR /app
COPY --from=build /app/target/release/hyperbase .
# Each password check allocates 19 MiB. Without a fixed threshold, glibc raises its
# own after the first one and then keeps that memory instead of returning it.
ENV MALLOC_MMAP_THRESHOLD_=131072
CMD ["./hyperbase"]